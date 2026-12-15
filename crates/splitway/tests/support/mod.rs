//! A scripted network, kernel and resolver, and a clock that jumps.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_trait::async_trait;
use futures_util::{StreamExt, stream::BoxStream};
use ipnet::IpNet;
use splitway::daemon::{
    Command, Daemon, Handle, Kernel, Notice, Outcome, Paths, Resolver, RuleState, RuleView,
    Snapshot, VpnHealth,
};
use splitway_core::{Config, DomainName, LocalNet, VpnConfig, VpnId};
use splitway_dns::Upstream;
use splitway_nm::{
    FailReason, Network, NmError, NmEvent, Physical, SavedProfile, Tunnel, VpnProfile, VpnState,
};
use tokio::{
    sync::{broadcast, mpsc},
    time::{Instant, sleep},
};

pub const ORIGINAL: SavedProfile = SavedProfile {
    never_default4: false,
    never_default6: true,
};

pub struct Vpn {
    pub state: VpnState,
    pub profile: SavedProfile,
    /// What happens when someone connects it.
    pub on_connect: OnConnect,
    /// Whether its DNS server answers.
    pub alive: bool,
    generation: u32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum OnConnect {
    Works,
    Fails,
    RejectsPassword,
}

pub struct World {
    pub vpns: BTreeMap<String, Vpn>,
    pub routes: BTreeMap<String, BTreeSet<IpNet>>,
    pub physical: Option<Physical>,
    pub domains: BTreeSet<String>,
    pub calls: Vec<(Duration, String)>,
    pub refreshed: Vec<String>,
    pub peers: HashSet<IpAddr>,
    /// The kernel ignores our routes, as when another program outranks them.
    pub kernel_ignores_routes: bool,
    pub refuse_routes: bool,
    events: Option<mpsc::UnboundedSender<NmEvent>>,
    start: Instant,
}

fn tunnel(name: &str, generation: u32) -> Tunnel {
    let number = if name == "office" { 1 } else { 2 };
    Tunnel {
        device: format!("/device/{name}/{generation}"),
        interface: format!("tun-{name}"),
        dns: vec![IpAddr::from([198, 51, 100, number])],
        has_ipv6: false,
        pushed: vec![],
    }
}

impl World {
    fn log(&mut self, call: impl Into<String>) {
        let at = self.start.elapsed();
        self.calls.push((at, call.into()));
    }

    fn emit(&self, event: NmEvent) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }

    pub fn up(&mut self, name: &str) {
        let vpn = self.vpns.get_mut(name).unwrap();
        vpn.generation += 1;
        let tunnel = tunnel(name, vpn.generation);
        self.routes.insert(tunnel.device.clone(), BTreeSet::new());
        vpn.state = VpnState::Up(tunnel);
        self.emit(NmEvent::VpnChanged(VpnId(name.into())));
    }

    pub fn down(&mut self, name: &str, by_user: bool) {
        self.vpns.get_mut(name).unwrap().state = VpnState::Down;
        self.emit(NmEvent::VpnStopped {
            vpn: VpnId(name.into()),
            by_user,
        });
    }

    pub fn network_is(&mut self, physical: Option<Physical>) {
        self.physical = physical;
        self.emit(NmEvent::NetworkChanged);
    }

    pub fn networkmanager_restarts(&mut self) {
        self.domains.clear();
        for routes in self.routes.values_mut() {
            routes.clear();
        }
        self.emit(NmEvent::Restarted);
    }

    pub fn routes_of(&self, name: &str) -> Vec<String> {
        let VpnState::Up(tunnel) = &self.vpns[name].state else {
            return vec![];
        };
        self.routes[&tunnel.device]
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    pub fn count(&self, call: &str) -> usize {
        self.calls.iter().filter(|(_, c)| c == call).count()
    }
}

#[derive(Clone)]
pub struct Fake(pub Arc<Mutex<World>>);

pub fn physical(dns: [u8; 4]) -> Physical {
    Physical {
        interface: "eth0".into(),
        dns: vec![dns.into()],
        local: LocalNet {
            gateways: vec![[192, 0, 2, 1].into()],
            vpn_servers: vec![],
            subnets: vec!["192.0.2.0/24".parse().unwrap()],
        },
    }
}

impl Fake {
    pub fn new() -> Self {
        let vpn = || Vpn {
            state: VpnState::Down,
            profile: ORIGINAL,
            on_connect: OnConnect::Works,
            alive: true,
            generation: 0,
        };
        Self(Arc::new(Mutex::new(World {
            vpns: BTreeMap::from([("lab".to_owned(), vpn()), ("office".to_owned(), vpn())]),
            routes: BTreeMap::new(),
            physical: Some(physical([192, 0, 2, 53])),
            domains: BTreeSet::new(),
            calls: vec![],
            refreshed: vec![],
            peers: HashSet::new(),
            kernel_ignores_routes: false,
            refuse_routes: false,
            events: None,
            start: Instant::now(),
        })))
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
}

#[async_trait]
impl Network for Fake {
    async fn profiles(&self) -> Result<Vec<VpnProfile>, NmError> {
        let world = self.world();
        Ok(world
            .vpns
            .keys()
            .map(|n| VpnProfile {
                id: VpnId(n.clone()),
                name: n.to_uppercase(),
            })
            .collect())
    }

    async fn state(&self, vpn: &VpnId) -> Result<VpnState, NmError> {
        Ok(self
            .world()
            .vpns
            .get(&vpn.0)
            .ok_or(NmError::UnknownVpn)?
            .state
            .clone())
    }

    async fn physical(&self) -> Result<Option<Physical>, NmError> {
        Ok(self.world().physical.clone())
    }

    async fn connect(&self, vpn: &VpnId) -> Result<(), NmError> {
        let mut world = self.world();
        world.log(format!("connect {}", vpn.0));
        match world.vpns[&vpn.0].on_connect {
            OnConnect::Works => world.up(&vpn.0),
            OnConnect::Fails => world.emit(NmEvent::VpnFailed(vpn.clone(), FailReason::Other(6))),
            OnConnect::RejectsPassword => {
                world.emit(NmEvent::VpnFailed(vpn.clone(), FailReason::Credentials));
            }
        }
        Ok(())
    }

    async fn disconnect(&self, vpn: &VpnId) -> Result<(), NmError> {
        let mut world = self.world();
        world.log(format!("disconnect {}", vpn.0));
        world.down(&vpn.0, true);
        Ok(())
    }

    async fn manage(&self, vpn: &VpnId) -> Result<SavedProfile, NmError> {
        let mut world = self.world();
        world.log(format!("manage {}", vpn.0));
        let split = SavedProfile {
            never_default4: true,
            never_default6: true,
        };
        Ok(std::mem::replace(
            &mut world.vpns.get_mut(&vpn.0).unwrap().profile,
            split,
        ))
    }

    async fn restore(&self, vpn: &VpnId, saved: &SavedProfile) -> Result<(), NmError> {
        self.world().vpns.get_mut(&vpn.0).unwrap().profile = *saved;
        Ok(())
    }

    async fn apply_routes(
        &self,
        tunnel: &Tunnel,
        add: &BTreeSet<IpNet>,
        remove: &BTreeSet<IpNet>,
    ) -> Result<(), NmError> {
        let mut world = self.world();
        world.log(format!("routes {}", tunnel.interface));
        if world.refuse_routes {
            return Err(NmError::Contended);
        }
        let routes = world
            .routes
            .get_mut(&tunnel.device)
            .ok_or(NmError::Contended)?;
        routes.retain(|r| !remove.contains(r));
        routes.extend(add);
        Ok(())
    }

    async fn ensure_dns_tun(&self, domains: &BTreeSet<DomainName>) -> Result<(), NmError> {
        self.world().domains = domains.iter().map(ToString::to_string).collect();
        Ok(())
    }

    async fn remove_dns_tun(&self) -> Result<(), NmError> {
        self.world().domains.clear();
        Ok(())
    }

    async fn events(&self) -> Result<BoxStream<'static, NmEvent>, NmError> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.world().events = Some(tx);
        let events =
            futures_util::stream::unfold(rx, |mut rx| async { Some((rx.recv().await?, rx)) });
        Ok(events.boxed())
    }
}

impl Kernel for Fake {
    fn route_interface(&self, ip: IpAddr) -> io::Result<String> {
        let world = self.world();
        let physical = world.physical.as_ref().map(|p| (0, p.interface.clone()));
        let tunnels = world.vpns.values().filter_map(|v| match &v.state {
            VpnState::Up(tunnel) if !world.kernel_ignores_routes => Some(tunnel),
            _ => None,
        });
        let routes = tunnels.flat_map(|t| {
            world.routes[&t.device]
                .iter()
                .map(|r| (r, t.interface.clone()))
        });
        let matching = routes
            .filter(|(r, _)| r.contains(&ip))
            .map(|(r, i)| (r.prefix_len(), i));
        matching
            .chain(physical)
            .max()
            .map(|(_, i)| i)
            .ok_or_else(|| io::ErrorKind::NetworkUnreachable.into())
    }

    fn tcp_peers(&self) -> io::Result<HashSet<IpAddr>> {
        Ok(self.world().peers.clone())
    }
}

#[async_trait]
impl Resolver for Fake {
    async fn alive(&self, upstream: &Upstream) -> bool {
        let world = self.world();
        world
            .vpns
            .iter()
            .any(|(name, v)| upstream.interface == format!("tun-{name}") && v.alive)
    }

    async fn refresh(&self, name: &DomainName) {
        self.world().refreshed.push(name.to_string());
    }
}

/// A daemon on a fake system, and what a test needs to poke it.
pub struct Rig {
    pub fake: Fake,
    pub daemon: Handle,
    pub dir: tempfile::TempDir,
    notices: broadcast::Receiver<Notice>,
}

pub fn office() -> VpnId {
    VpnId("office".into())
}

pub const ALWAYS_ON: VpnConfig = VpnConfig {
    managed: true,
    connect_at_login: true,
    reconnect: true,
};

pub fn config(rules: &[(&str, &str)], vpns: &[&str]) -> Config {
    let mut config = Config::default();
    for (target, vpn) in rules {
        config
            .rules
            .add(
                target.parse().unwrap(),
                VpnId((*vpn).into()),
                &LocalNet::default(),
            )
            .unwrap();
    }
    config.vpns = vpns
        .iter()
        .map(|v| (VpnId((*v).into()), ALWAYS_ON))
        .collect();
    config
}

impl Rig {
    /// Starts with these rules, and the VPNs they name managed and connected.
    pub async fn start(rules: &[(&str, &str)]) -> Self {
        let mut vpns: Vec<&str> = rules.iter().map(|(_, vpn)| *vpn).collect();
        vpns.push("office");
        vpns.sort_unstable();
        vpns.dedup();
        Self::with(
            Fake::new(),
            config(rules, &vpns),
            tempfile::tempdir().unwrap(),
        )
        .await
    }

    pub async fn with(fake: Fake, config: Config, dir: tempfile::TempDir) -> Self {
        let paths = Paths {
            config: dir.path().join("config.toml"),
            state: dir.path().join("state.json"),
        };
        let resolver = Arc::new(fake.clone());
        let daemon = Daemon::spawn(
            config,
            Arc::new(fake.clone()),
            Arc::new(fake.clone()),
            |_| resolver,
            paths,
        );
        let notices = daemon.notices();
        let rig = Self {
            fake,
            daemon,
            dir,
            notices,
        };
        rig.settle().await;
        rig
    }

    /// Lets everything that is due happen.
    pub async fn settle(&self) {
        sleep(Duration::from_secs(1)).await;
    }

    pub async fn wait(&self, seconds: u64) {
        sleep(Duration::from_secs(seconds)).await;
    }

    pub async fn add(&self, target: &str) -> Outcome {
        self.send(Command::AddRule {
            target: target.into(),
            vpn: office(),
        })
        .await
    }

    pub async fn send(&self, command: Command) -> Outcome {
        self.daemon.send(command).await.unwrap()
    }

    /// Pretends that a name of the rule at `index` resolved to `ip`.
    pub async fn learn(&self, index: usize, ip: [u8; 4]) {
        use splitway_dns::Policy;
        let rule = self.snapshot().rules[index].id;
        self.daemon
            .policy()
            .learned(rule, &[(ip.into(), Duration::from_mins(1))])
            .await;
    }

    pub fn snapshot(&self) -> Snapshot {
        self.daemon.snapshot().borrow().clone()
    }

    pub fn rule(&self, index: usize) -> RuleView {
        self.snapshot().rules[index].clone()
    }

    pub fn state(&self, index: usize) -> RuleState {
        self.rule(index).state
    }

    pub fn health(&self) -> VpnHealth {
        self.snapshot()
            .vpns
            .iter()
            .find(|v| v.id == office())
            .unwrap()
            .health
    }

    pub fn notices(&mut self) -> Vec<Notice> {
        std::iter::from_fn(|| self.notices.try_recv().ok()).collect()
    }

    pub fn routes(&self) -> Vec<String> {
        self.fake.world().routes_of("office")
    }

    pub fn connections(&self) -> usize {
        self.fake.world().count("connect office")
    }
}
