//! Reading the system's network, and bringing it in line with the rules.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
};

use ipnet::IpNet;
use splitway_core::{LocalNet, RuleSet, VpnId, effective, plan, routing_domains};
use splitway_nm::{DnsScope, NmError, VpnState};
use tokio::time::Instant;
use tracing::warn;

use super::{
    engine::{Engine, RETRY},
    health::Health,
    policy::{Routing, VpnDns},
    state::{Applied, Paused},
    vpn::{Vpn, upstream},
};

impl Engine {
    pub(super) async fn sync(&mut self) {
        self.sync_at = None;
        self.refresh().await;
        self.apply().await;
    }

    /// Reads what NetworkManager has now.
    pub(super) async fn refresh(&mut self) {
        if let Err(error) = self.read_network().await {
            warn!(%error, "the network state could not be read");
            self.sync_in(RETRY);
        }
        self.plan_reconnection();
    }

    async fn read_network(&mut self) -> Result<(), NmError> {
        let network = self.outside.system.network.clone();
        let profiles = network.profiles().await?;
        self.vpns
            .retain(|id, _| profiles.iter().any(|profile| profile.id == *id));
        let mut from_outside = Vec::new();
        for profile in profiles {
            let (state, connection) = network.status(&profile.id).await?;
            let config = self
                .config
                .vpns
                .get(&profile.id)
                .copied()
                .unwrap_or_default();
            let vpn = self.vpns.entry(profile.id.clone());
            let vpn = vpn.or_insert_with(|| Vpn::new(profile.name.clone(), config));
            vpn.name = profile.name;
            vpn.routable = profile.routable;
            // Only a connection that begins can come from someone. One that is
            // up negotiates again at times, and that is nobody's wish.
            if connection.is_some() && connection != vpn.connection {
                vpn.from_outside = self.started && connection != vpn.ours;
            }
            vpn.connection = connection;
            match &state {
                VpnState::Up(tunnel) => {
                    if vpn
                        .tunnel()
                        .is_none_or(|current| current.device != tunnel.device)
                    {
                        vpn.health = Health::default();
                        vpn.next_probe = Instant::now();
                        vpn.backoff.reset();
                        vpn.retry_at = None;
                        vpn.auth_failed = false;
                        vpn.stopping = false;
                        vpn.leaving = false;
                        vpn.connect_once = false;
                        vpn.wanted = true;
                        if std::mem::take(&mut vpn.from_outside) && vpn.config.managed {
                            from_outside.push(profile.id.clone());
                        }
                        self.refresh_names_at = Instant::now();
                    }
                    let applied = self.state.applied.entry(profile.id).or_default();
                    if applied.device != tunnel.device {
                        *applied = Applied {
                            device: tunnel.device.clone(),
                            routes: BTreeSet::new(),
                        };
                    }
                    let theirs = tunnel
                        .routes
                        .iter()
                        .filter(|r| !applied.routes.contains(*r));
                    vpn.pushed = theirs.copied().collect();
                }
                VpnState::Down => {
                    vpn.from_outside = false;
                    vpn.pushed.clear();
                    vpn.leaving = false;
                    self.state.applied.remove(&profile.id);
                }
                VpnState::Connecting | VpnState::NeedsAuth | VpnState::Activated => {}
            }
            vpn.state = state;
        }
        for id in from_outside {
            self.give_all_traffic(&id);
        }
        let physical = network.physical().await?;
        if self.physical.is_none() && physical.is_some() {
            for vpn in self.vpns.values_mut() {
                vpn.backoff.reset();
                vpn.retry_at = None;
            }
        }
        self.physical = physical;
        if self
            .domains
            .as_ref()
            .is_some_and(|scope| *scope != DnsScope::Domains(BTreeSet::new()))
            && !network.has_dns_tun().await?
        {
            self.domains = None;
        }
        Ok(())
    }

    fn plan_reconnection(&mut self) {
        if self.suspended || self.physical.is_none() {
            return;
        }
        let now = Instant::now();
        for vpn in self.vpns.values_mut() {
            if vpn.state != VpnState::Down || vpn.retry_at.is_some() || vpn.auth_failed {
                continue;
            }
            if vpn.connect_once {
                vpn.retry_at = Some(now);
            } else if vpn.wanted && vpn.config.managed && vpn.config.reconnect {
                vpn.retry_at = Some(now + vpn.backoff.next());
            }
        }
    }

    /// A restart of the daemon must not turn on what the user turned off.
    fn remember_paused(&mut self) {
        let Some(session) = self.outside.system.session.clone().filter(|_| self.ready) else {
            return;
        };
        let off = self
            .managed()
            .filter(|(_, vpn)| vpn.config.connect_at_login && !vpn.wanted);
        let vpns = off.map(|(id, _)| id.clone()).collect();
        self.state.paused = Paused { session, vpns };
    }

    /// Brings routes, DNS and everything shown in line with the rules.
    pub(super) async fn apply(&mut self) {
        let local = self.local();
        let plan = plan(&self.config.rules, &self.state.learned, &local);
        let healthy: BTreeSet<VpnId> = self
            .vpns
            .iter()
            .filter(|(_, vpn)| vpn.is_healthy())
            .map(|(id, _)| id.clone())
            .collect();
        self.apply_routes(effective(&plan, &healthy), &local).await;
        self.apply_dns().await;
        self.share_routing();
        self.track_outages();
        self.publish(&plan);
        self.remember_paused();
        self.store();
    }

    async fn apply_routes(
        &mut self,
        mut wanted: BTreeMap<VpnId, BTreeSet<IpNet>>,
        local: &LocalNet,
    ) {
        let mut refused = BTreeSet::new();
        // The rules of that VPN work all the same.
        let mut unknown_server = false;
        for (id, vpn) in &mut self.vpns {
            let put_back = std::mem::take(&mut vpn.put_back);
            let Some(tunnel) = vpn.tunnel() else { continue };
            let Some(applied) = self.state.applied.get_mut(id) else {
                continue;
            };
            let mut routes = wanted.remove(id).unwrap_or_default();
            if vpn.config.managed {
                // An unresponsive VPN keeps this one, to notice when it is back.
                let reachable = |ip: &&IpAddr| {
                    !local.gateways.contains(*ip) && !local.vpn_servers.contains(*ip)
                };
                if vpn.takes_all() {
                    if local.vpn_servers.is_empty() {
                        // Without its own way to the server, the tunnel would
                        // carry itself and stop working.
                        warn!("the way to the VPN server is not known yet");
                        unknown_server = true;
                    } else {
                        routes.extend(everything(tunnel.has_ipv6));
                    }
                }
                routes.extend(
                    tunnel
                        .dns
                        .iter()
                        .filter(reachable)
                        .map(|ip| IpNet::from(*ip)),
                );
            }
            // These exist already and are not ours to remove later.
            routes.retain(|route| !vpn.pushed.contains(route));
            let add: BTreeSet<_> = if put_back {
                routes.clone()
            } else {
                routes.difference(&applied.routes).copied().collect()
            };
            let remove: BTreeSet<_> = applied.routes.difference(&routes).copied().collect();
            if add.is_empty() && remove.is_empty() {
                continue;
            }
            match self
                .outside
                .system
                .network
                .apply_routes(tunnel, &add, &remove)
                .await
            {
                Ok(()) => applied.routes = routes,
                Err(error) => {
                    warn!(%error, "routes could not be changed");
                    refused.insert(id.clone());
                }
            }
        }
        if !refused.is_empty() || unknown_server {
            self.sync_in(RETRY);
        }
        self.refused = refused;
    }

    async fn apply_dns(&mut self) {
        let mut rules = RuleSet::default();
        for (index, rule) in self.config.rules.iter().enumerate() {
            if self
                .vpns
                .get(&rule.vpn)
                .is_some_and(|vpn| vpn.config.managed)
            {
                rules.restore(index, rule.clone());
            }
        }
        let domains = if self.vpns.values().any(Vpn::takes_all) {
            DnsScope::Everything
        } else {
            DnsScope::Domains(routing_domains(&rules))
        };
        if self.domains.as_ref() == Some(&domains) {
            return;
        }
        match self.outside.system.network.ensure_dns_tun(&domains).await {
            Ok(()) => self.domains = Some(domains),
            Err(error) => {
                warn!(%error, "the DNS device could not be set up");
                self.domains = None;
                self.sync_in(RETRY);
            }
        }
    }

    fn share_routing(&self) {
        let vpns = self.managed().map(|(id, vpn)| {
            let upstream = vpn.is_healthy().then(|| vpn.upstream()).flatten();
            let has_ipv6 = vpn.is_healthy() && vpn.tunnel().is_some_and(|t| t.has_ipv6);
            (id.clone(), VpnDns { upstream, has_ipv6 })
        });
        self.out.policy.set(Routing {
            all: self
                .vpns
                .iter()
                .find(|(_, vpn)| vpn.takes_all())
                .map(|(id, _)| id.clone()),
            rules: self.config.rules.clone(),
            vpns: vpns.collect(),
            physical: self
                .physical
                .as_ref()
                .and_then(|p| upstream(&p.interface, &p.dns)),
        });
    }
}

/// Two halves instead of one default route: they win over the one of the
/// physical connection without touching it.
fn everything(with_ipv6: bool) -> impl Iterator<Item = IpNet> {
    let halves: &[&str] = if with_ipv6 {
        &["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"]
    } else {
        &["0.0.0.0/1", "128.0.0.0/1"]
    };
    halves.iter().filter_map(|half| half.parse().ok())
}
