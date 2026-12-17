//! What users see: the state of every rule and VPN.

use std::{collections::BTreeSet, net::IpAddr};

use ipnet::IpNet;
use splitway_api::Cause;
use splitway_core::{Issue, RoutePlan, Rule, Target, VpnId};
use splitway_tailscale::TsState;
use tokio::time::Instant;

use super::{
    RuleState, RuleView, Snapshot, VpnView,
    engine::{Engine, REPAIR, SETTLE},
    vpn::Vpn,
};

impl Engine {
    pub(super) fn publish(&mut self, plan: &RoutePlan) {
        let mut broken = BTreeSet::new();
        let rules = self.config.rules.iter().map(|rule| {
            let (state, cause) = self.rule_state(rule, plan, &mut broken);
            let addresses = match &rule.target {
                Target::Net(net) if net.prefix_len() == net.max_prefix_len() => vec![net.addr()],
                Target::Net(_) => vec![],
                _ => self.state.learned.addresses(rule.id).collect(),
            };
            RuleView {
                id: rule.id,
                target: rule.target.to_string(),
                vpn: rule.vpn.clone(),
                enabled: rule.enabled,
                state,
                cause,
                addresses,
            }
        });
        let rules = rules.collect();
        let vpns = self.vpns.iter().map(|(id, vpn)| VpnView {
            id: id.clone(),
            name: vpn.name.clone(),
            config: vpn.config,
            supported: vpn.routable,
            health: vpn.view(),
            carries_all: vpn.takes_all() && self.carries_all(vpn),
            interface: vpn.tunnel().map(|tunnel| tunnel.interface.clone()),
            pushed: vpn.pushed.clone(),
        });
        let snapshot = Snapshot {
            vpns: vpns.collect(),
            rules,
            tailscale: self.tailscale.status.clone(),
            direct_interface: self.physical.as_ref().map(|p| p.interface.clone()),
            notifications: self.config.notifications,
            can_undo: self.removed.is_some(),
        };
        self.out.publish.send_if_modified(|current| {
            let changed = *current != snapshot;
            *current = snapshot;
            changed
        });
        self.repair(&broken);
    }

    /// Asks the kernel about one address of each half of the internet.
    fn carries_all(&self, vpn: &Vpn) -> bool {
        let halves = [IpAddr::from([1, 1, 1, 1]), IpAddr::from([129, 0, 0, 1])];
        vpn.tunnel().is_some_and(|tunnel| {
            halves.iter().all(|ip| {
                let interface = self.outside.system.kernel.route_interface(*ip);
                interface.is_ok_and(|interface| interface == tunnel.interface)
            })
        })
    }

    /// The VPN a destination uses although Splitway did not route it there:
    /// one that carries everything, or that the user manages alone.
    fn other_carrier(&self, rule: &Rule) -> Option<(&VpnId, &Vpn)> {
        let known = match &rule.target {
            Target::Net(range) => Some(range.addr()),
            _ => self.state.learned.addresses(rule.id).next(),
        };
        let Some(address) = known else {
            return self.vpns.iter().find(|(_, vpn)| vpn.takes_all());
        };
        let interface = self.outside.system.kernel.route_interface(address).ok()?;
        let uses = |vpn: &Vpn| {
            vpn.tunnel()
                .is_some_and(|tunnel| tunnel.interface == interface)
        };
        self.vpns.iter().find(|(_, vpn)| uses(vpn))
    }

    /// Puts back routes the kernel no longer has.
    fn repair(&mut self, broken: &BTreeSet<VpnId>) {
        let now = Instant::now();
        for id in broken {
            let Some(vpn) = self.vpns.get_mut(id) else {
                continue;
            };
            if vpn.next_repair <= now {
                vpn.next_repair = now + REPAIR;
                vpn.put_back = true;
                self.sync_in(SETTLE);
            }
        }
    }

    fn rule_state(
        &self,
        rule: &Rule,
        plan: &RoutePlan,
        broken: &mut BTreeSet<VpnId>,
    ) -> (RuleState, Option<Cause>) {
        if !rule.enabled {
            return (RuleState::Disabled, None);
        }
        match plan.issues.get(&rule.id) {
            Some(Issue::Conflict { winner }) => {
                let winner = self.config.rules.iter().find(|r| r.id == *winner);
                let cause = winner.map(|winner| Cause::EarlierRule {
                    target: winner.target.to_string(),
                    vpn: self
                        .vpns
                        .get(&winner.vpn)
                        .map_or(&winner.vpn.0, |vpn| &vpn.name)
                        .clone(),
                });
                return (RuleState::Conflict, cause);
            }
            Some(Issue::LimitReached) => {
                return (RuleState::Error, Some(Cause::TooManyAddresses));
            }
            Some(Issue::UnsafeAddress(address)) => {
                return (
                    RuleState::Error,
                    Some(Cause::LocalAddress { address: *address }),
                );
            }
            Some(Issue::ShadowedByTailscale { exit_node }) => {
                let status = self.tailscale.status.as_ref();
                let running = status.is_some_and(|status| status.state == TsState::Running);
                let cause = match exit_node.clone() {
                    Some(node) => Cause::ExitNode { node },
                    None if running => Cause::Tailscale,
                    None => Cause::TailscaleAddress,
                };
                return (RuleState::Shadowed, Some(cause));
            }
            None => {}
        }
        let Some(vpn) = self.vpns.get(&rule.vpn) else {
            return (RuleState::Error, Some(Cause::VpnMissing));
        };
        let (true, Some(tunnel)) = (vpn.is_healthy(), vpn.tunnel()) else {
            return match self.other_carrier(rule) {
                Some((id, _)) if *id == rule.vpn => (RuleState::ViaVpn, None),
                Some((_, other)) => (
                    RuleState::OtherVpn,
                    Some(Cause::OtherVpn {
                        vpn: other.name.clone(),
                    }),
                ),
                None => (RuleState::Direct, None),
            };
        };
        let destinations: Vec<IpAddr> = match &rule.target {
            // Part of a range can belong to another VPN, so ask about a part that is ours.
            Target::Net(range) => {
                let applied = self.state.applied.get(&rule.vpn);
                let routes = applied.into_iter().flat_map(|applied| &applied.routes);
                let pushed = vpn.pushed.iter();
                routes
                    .chain(pushed)
                    .find(|r| range.contains(*r))
                    .map(IpNet::addr)
                    .into_iter()
                    .collect()
            }
            _ => self.state.learned.addresses(rule.id).collect(),
        };
        if destinations.is_empty() || self.refused.contains(&rule.vpn) {
            return (RuleState::Pending, None);
        }
        for address in destinations {
            let cause = match self.outside.system.kernel.route_interface(address) {
                Ok(interface) if interface == tunnel.interface => continue,
                Ok(interface) => Cause::OtherInterface { address, interface },
                Err(_) => Cause::NoRoute { address },
            };
            broken.insert(rule.vpn.clone());
            return (RuleState::Error, Some(cause));
        }
        (RuleState::ViaVpn, None)
    }
}
