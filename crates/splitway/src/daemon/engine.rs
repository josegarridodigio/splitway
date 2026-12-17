//! The single task that owns all state.
//!
//! Everything happens in one loop: a request, an event or a deadline changes
//! what is wanted, and [`Engine::apply`] brings the system in line with it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures_util::{StreamExt, stream::BoxStream};
use splitway_core::{Config, DomainName, LocalNet, Rule, RuleId, Target, VpnId};
use splitway_nm::{DnsScope, FailReason, Network, NmEvent, Physical, VpnState};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    time::{Instant, sleep_until, timeout},
};
use tracing::{info, warn};

use super::{
    DaemonPolicy, Input, Notice, Paths, Resolver, Snapshot, System,
    health::{Health, PROBE_INTERVAL},
    state::State,
    tailscale::Watch,
    vpn::{Outage, Vpn},
};

/// NetworkManager reports one change as a burst of events.
pub(super) const SETTLE: Duration = Duration::from_millis(100);
/// When to try again what the system refused.
pub(super) const RETRY: Duration = Duration::from_secs(5);
/// How long a VPN may be down before the user is told.
const GRACE: Duration = Duration::from_secs(5);
/// The same after waking up, when every VPN has to start over.
const WAKE_GRACE: Duration = Duration::from_secs(30);
const REFRESH_NAMES: Duration = Duration::from_mins(5);
/// How long it may take to stop, with or without NetworkManager.
const SHUTDOWN: Duration = Duration::from_secs(3);
const EXPIRE: Duration = Duration::from_mins(10);
/// How often routes that vanished are put back, so as not to fight another program.
pub(super) const REPAIR: Duration = Duration::from_mins(1);

/// What the daemon acts on.
pub(super) struct Outside {
    pub(super) system: System,
    pub(super) resolver: Arc<dyn Resolver>,
}

/// Where the daemon reports to.
pub(super) struct Outputs {
    pub(super) input: mpsc::WeakSender<Input>,
    pub(super) publish: watch::Sender<Snapshot>,
    pub(super) notices: broadcast::Sender<Notice>,
    pub(super) policy: DaemonPolicy,
}

pub(super) struct Engine {
    pub(super) config: Config,
    pub(super) state: State,
    pub(super) stored: State,
    pub(super) vpns: BTreeMap<VpnId, Vpn>,
    pub(super) physical: Option<Physical>,
    pub(super) tailscale: Watch,
    /// The domains the DNS device has, unless it has to be set up again.
    pub(super) domains: Option<DnsScope>,
    pub(super) removed: Option<(usize, Rule)>,
    pub(super) refused: BTreeSet<VpnId>,
    pub(super) suspended: bool,
    /// False while the daemon looks around for the first time.
    pub(super) started: bool,
    /// Once it is decided which VPNs to connect.
    pub(super) ready: bool,
    pub(super) awake_since: Option<Instant>,
    pub(super) sync_at: Option<Instant>,
    pub(super) refresh_names_at: Instant,
    pub(super) expire_at: Instant,
    pub(super) outside: Outside,
    pub(super) out: Outputs,
    pub(super) paths: Paths,
}

pub(super) async fn run(
    config: Config,
    outside: Outside,
    out: Outputs,
    mut inbox: mpsc::Receiver<Input>,
    mut stop: mpsc::Receiver<oneshot::Sender<()>>,
    paths: Paths,
) {
    let mut engine = Engine::new(config, outside, out, paths);
    let done = tokio::select! {
        // Whatever is half done can wait for an answer that does not come.
        Some(done) = stop.recv() => done,
        () = work(&mut engine, &mut inbox) => return,
    };
    if timeout(SHUTDOWN, engine.shut_down()).await.is_err() {
        // The service removes it too, once this process has ended.
        warn!("the DNS device could not be removed in time");
    }
    let _ = done.send(());
}

async fn work(engine: &mut Engine, inbox: &mut mpsc::Receiver<Input>) {
    let mut events = subscribe(&engine.outside.system.network).await;
    engine.start().await;
    loop {
        engine.run_due().await;
        let next = engine.next_deadline();
        tokio::select! {
            input = inbox.recv() => match input {
                Some(input) => engine.receive(input).await,
                None => return,
            },
            event = next_event(&mut events) => {
                if let Some(event) = event {
                    engine.observe(event);
                } else {
                    tokio::time::sleep(RETRY).await;
                    events = subscribe(&engine.outside.system.network).await;
                    engine.observe(NmEvent::Restarted);
                }
            }
            () = sleep_until(next) => {}
        }
    }
}

async fn subscribe(network: &Arc<dyn Network>) -> Option<BoxStream<'static, NmEvent>> {
    network
        .events()
        .await
        .inspect_err(|error| warn!(%error, "no network events"))
        .ok()
}

async fn next_event(events: &mut Option<BoxStream<'static, NmEvent>>) -> Option<NmEvent> {
    events.as_mut()?.next().await
}

impl Engine {
    fn new(config: Config, outside: Outside, out: Outputs, paths: Paths) -> Self {
        let mut state = State::load(&paths.state).unwrap_or_else(|error| {
            // Kept aside: it may hold the original values of the user's profiles.
            let aside = paths.state.with_extension("broken");
            warn!(%error, aside = %aside.display(), "the saved state is not readable");
            let _ = fs::rename(&paths.state, aside);
            State::default()
        });
        let known: BTreeSet<RuleId> = config.rules.iter().map(|rule| rule.id).collect();
        state.learned.retain_rules(&known);
        let now = Instant::now();
        Self {
            config,
            stored: state.clone(),
            state,
            vpns: BTreeMap::new(),
            physical: None,
            tailscale: Watch::new(),
            domains: None,
            removed: None,
            refused: BTreeSet::new(),
            suspended: false,
            started: false,
            ready: false,
            awake_since: None,
            sync_at: None,
            refresh_names_at: now + REFRESH_NAMES,
            expire_at: now + EXPIRE,
            outside,
            out,
            paths,
        }
    }

    async fn start(&mut self) {
        self.refresh().await;
        self.started = true;
        let managed = self.managed();
        let managed: Vec<_> = managed.map(|(id, v)| (id.clone(), v.routable)).collect();
        for (id, routable) in managed {
            if !routable {
                if let Err(error) = self.release(&id).await {
                    warn!(%error, "a VPN over PPP could not be given back its settings");
                }
            } else if let Err(error) = self.split(&id).await {
                warn!(%error, "a VPN could not be prepared");
            }
        }
        let paused = std::mem::take(&mut self.state.paused);
        let same_session = self.outside.system.session.as_ref() == Some(&paused.session);
        for (id, vpn) in self.vpns.iter_mut().filter(|(_, vpn)| vpn.config.managed) {
            let down = vpn.state == VpnState::Down;
            if down && same_session && paused.vpns.contains(id) {
                continue;
            }
            vpn.wanted |= vpn.config.connect_at_login || !down;
            vpn.connect_once |= vpn.config.connect_at_login && down;
        }
        self.ready = true;
        self.sync().await;
    }

    async fn shut_down(&mut self) {
        // First what cannot fail.
        self.store();
        if let Err(error) = self.outside.system.network.remove_dns_tun().await {
            warn!(%error, "the DNS device could not be removed");
        }
    }

    pub(super) fn managed(&self) -> impl Iterator<Item = (&VpnId, &Vpn)> {
        self.vpns.iter().filter(|(_, vpn)| vpn.config.managed)
    }

    pub(super) fn local(&self) -> LocalNet {
        let local = self.physical.as_ref().map_or_default(|p| p.local.clone());
        LocalNet {
            tailscale: self.tailscale.net(),
            ..local
        }
    }

    // Deadlines

    fn next_deadline(&self) -> Instant {
        let mut next = self.refresh_names_at.min(self.expire_at);
        next = self.sync_at.map_or(next, |at| at.min(next));
        next = self.tailscale.poll_at.map_or(next, |at| at.min(next));
        for vpn in self.vpns.values() {
            if !self.suspended {
                next = vpn.retry_at.map_or(next, |at| at.min(next));
                if self.can_probe(vpn) {
                    next = next.min(vpn.next_probe);
                }
            }
            if let Outage::Pending(at) = vpn.outage {
                next = next.min(at);
            }
        }
        next
    }

    async fn run_due(&mut self) {
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= Instant::now());
        if due(self.sync_at) {
            self.sync().await;
        }
        self.reconnect_due().await;
        self.poll_tailscale_due();
        self.announce_outages();
        self.probe_due();
        if due(Some(self.refresh_names_at)) {
            self.refresh_names_at = Instant::now() + REFRESH_NAMES;
            self.refresh_names(None);
        }
        if due(Some(self.expire_at)) {
            self.expire_at = Instant::now() + EXPIRE;
            self.forget_old_changes();
            self.expire().await;
        }
    }

    pub(super) fn sync_in(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.sync_at = Some(self.sync_at.map_or(at, |planned| planned.min(at)));
    }

    async fn reconnect_due(&mut self) {
        if self.suspended {
            return;
        }
        let now = Instant::now();
        let due = self
            .vpns
            .iter_mut()
            .filter(|(_, vpn)| vpn.retry_at.is_some_and(|at| at <= now));
        let mut to_connect = Vec::new();
        for (id, vpn) in due {
            vpn.retry_at = None;
            // Without a network the attempt waits for one, in `plan_reconnection`.
            if vpn.state == VpnState::Down && self.physical.is_some() {
                vpn.connect_once = false;
                to_connect.push(id.clone());
            }
        }
        for id in to_connect {
            let begun = self.outside.system.network.connect(&id).await;
            match (begun, self.vpns.get_mut(&id)) {
                (Ok(connection), Some(vpn)) => {
                    // At once, or a request that comes now would begin another.
                    vpn.state = VpnState::Connecting;
                    vpn.connection = Some(connection.clone());
                    vpn.ours = Some(connection);
                    vpn.from_outside = false;
                }
                (Err(error), _) => warn!(%error, "a VPN could not be connected"),
                (Ok(_), None) => {}
            }
            self.sync_in(SETTLE);
        }
    }

    fn can_probe(&self, vpn: &Vpn) -> bool {
        !self.suspended && vpn.config.managed && vpn.upstream().is_some()
    }

    fn probe_due(&mut self) {
        let now = Instant::now();
        let due: Vec<_> = self
            .vpns
            .iter()
            .filter(|(_, vpn)| self.can_probe(vpn) && vpn.next_probe <= now)
            .filter_map(|(id, vpn)| {
                Some((id.clone(), vpn.tunnel()?.device.clone(), vpn.upstream()?))
            })
            .collect();
        for (id, device, upstream) in due {
            if let Some(vpn) = self.vpns.get_mut(&id) {
                vpn.next_probe = now + PROBE_INTERVAL;
            }
            let (resolver, input) = (self.outside.resolver.clone(), self.out.input.clone());
            tokio::spawn(async move {
                let alive = resolver.alive(&upstream).await;
                if let Some(input) = input.upgrade() {
                    let _ = input
                        .send(Input::Probed {
                            vpn: id,
                            device,
                            alive,
                        })
                        .await;
                }
            });
        }
    }

    /// Resolves exact names again, so that their routes follow them. With a
    /// rule, only its own name.
    pub(super) fn refresh_names(&self, only: Option<RuleId>) {
        let rules = self.config.rules.iter().filter(|rule| {
            let managed = self
                .vpns
                .get(&rule.vpn)
                .is_some_and(|vpn| vpn.config.managed);
            rule.enabled && managed && only.is_none_or(|id| id == rule.id)
        });
        let names: Vec<DomainName> = rules
            .filter_map(|rule| match &rule.target {
                Target::Domain(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        let resolver = self.outside.resolver.clone();
        tokio::spawn(async move {
            for name in names {
                resolver.refresh(&name).await;
            }
        });
    }

    async fn expire(&mut self) {
        match self.outside.system.kernel.tcp_peers() {
            Ok(in_use) => {
                self.state.learned.expire(SystemTime::now(), &in_use);
                self.apply().await;
            }
            // Without knowing what is in use, nothing is safe to forget.
            Err(error) => warn!(%error, "open connections could not be listed"),
        }
    }

    // Outages

    pub(super) fn track_outages(&mut self) {
        let now = Instant::now();
        let waking = self.awake_since.is_some_and(|at| now < at + WAKE_GRACE);
        let grace = if waking { WAKE_GRACE } else { GRACE };
        let mut back = Vec::new();
        for vpn in self.vpns.values_mut() {
            if vpn.is_healthy() {
                if vpn.outage == Outage::Announced {
                    back.push(Notice::VpnBack(vpn.name.clone()));
                }
                vpn.outage = Outage::None;
                vpn.carrying = true;
            } else if vpn.carrying && vpn.wanted && vpn.outage == Outage::None && !self.suspended {
                vpn.outage = Outage::Pending(now + grace);
            }
        }
        for notice in back {
            self.notify(notice);
        }
    }

    fn announce_outages(&mut self) {
        let now = Instant::now();
        let mut lost = Vec::new();
        for vpn in self.vpns.values_mut() {
            if matches!(vpn.outage, Outage::Pending(at) if at <= now) {
                vpn.outage = Outage::Announced;
                lost.push(Notice::VpnLost(vpn.name.clone()));
            }
        }
        for notice in lost {
            self.notify(notice);
        }
    }

    pub(super) fn notify(&self, notice: Notice) {
        if self.config.notifications {
            // Nobody listening is fine.
            let _ = self.out.notices.send(notice);
        }
    }

    // Input

    fn observe(&mut self, event: NmEvent) {
        match event {
            NmEvent::VpnChanged(_) | NmEvent::NetworkChanged => {}
            NmEvent::VpnFailed(id, reason) => {
                let Some(vpn) = self.vpns.get_mut(&id) else {
                    return;
                };
                vpn.retry_at = None;
                if reason == FailReason::Credentials {
                    vpn.auth_failed = true;
                    // Its own notice replaces the one about the outage.
                    vpn.outage = Outage::Announced;
                    let notice = Notice::AuthFailed(vpn.name.clone());
                    self.notify(notice);
                }
            }
            NmEvent::VpnStopped {
                vpn: id,
                connection,
                by_user,
            } => {
                let Some(vpn) = self.vpns.get_mut(&id) else {
                    return;
                };
                // The end of the previous one can be heard when the next has begun.
                let previous = vpn
                    .connection
                    .as_ref()
                    .is_some_and(|now| *now != connection);
                if vpn.stopping {
                    vpn.stopping = false;
                } else if by_user && !previous {
                    vpn.give_up();
                }
            }
            NmEvent::Restarted => {
                info!("NetworkManager started again");
                self.domains = None;
                for vpn in self.vpns.values_mut() {
                    vpn.put_back = true;
                    // It numbers its connections from the start again.
                    vpn.connection = None;
                    vpn.ours = None;
                }
            }
        }
        self.tailscale.poll_soon();
        self.sync_in(SETTLE);
    }

    async fn receive(&mut self, input: Input) {
        match input {
            Input::Request(request, reply) => self.execute(request, reply).await,
            Input::ClearHistory(done) => {
                self.state.history.clear();
                self.store();
                let _ = done.send(());
            }
            Input::History(reply) => {
                self.forget_old_changes();
                let _ = reply.send(self.state.history.clone());
            }
            Input::Learned(rule, addresses, routed) => {
                if self.config.rules.iter().any(|r| r.id == rule && r.enabled) {
                    for (ip, ttl) in addresses {
                        self.state.learned.observe(rule, ip, ttl, SystemTime::now());
                    }
                    self.apply().await;
                }
                let _ = routed.send(());
            }
            Input::Probed {
                vpn: id,
                device,
                alive,
            } => {
                let Some(vpn) = self.vpns.get_mut(&id) else {
                    return;
                };
                if vpn.tunnel().is_some_and(|tunnel| tunnel.device == device) {
                    let before = vpn.health.is_responsive();
                    vpn.health.record(alive);
                    if vpn.health.is_responsive() != before {
                        self.apply().await;
                    }
                }
            }
            Input::Suspending(suspending) => {
                self.suspended = suspending;
                if !suspending {
                    let now = Instant::now();
                    self.awake_since = Some(now);
                    for vpn in self.vpns.values_mut() {
                        // What was measured before sleeping says nothing now.
                        vpn.health = Health::default();
                        vpn.next_probe = now;
                    }
                    self.refresh_names_at = now + SETTLE;
                    self.sync_in(SETTLE);
                }
            }
            Input::Tailscale {
                turn,
                status,
                action,
            } => {
                self.tailscale_answered(turn, status, action.map(|action| *action))
                    .await;
            }
        }
    }
}
