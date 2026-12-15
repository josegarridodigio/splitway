//! What users see: the state of every rule and VPN.

use std::{collections::BTreeSet, net::IpAddr};

use ipnet::IpNet;
use splitway_api::Cause;
use splitway_core::{Issue, RoutePlan, Rule, Target, Via, VpnId};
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
                via: rule.via.clone(),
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
            tailscale_on_demand: self.config.tailscale_on_demand,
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
                    vpn: self.via_name(&winner.via),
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
                let exit_node = exit_node.clone();
                let cause = exit_node.map(|node| Cause::ExitNode { node });
                let cause = cause.unwrap_or(if running {
                    Cause::Tailscale
                } else {
                    Cause::TailscaleAddress
                });
                return (RuleState::Shadowed, Some(cause));
            }
            None => {}
        }
        let id = match &rule.via {
            Via::Vpn(id) => id,
            Via::Tailscale(profile) => return self.tailscale_rule_state(rule, profile),
        };
        let Some(vpn) = self.vpns.get(id) else {
            return (RuleState::Error, Some(Cause::VpnMissing));
        };
        let (true, Some(tunnel)) = (vpn.is_healthy(), vpn.tunnel()) else {
            return (RuleState::Direct, None);
        };
        let destinations: Vec<IpAddr> = match &rule.target {
            // Part of a range can belong to another VPN, so ask about a part that is ours.
            Target::Net(range) => {
                let applied = self.state.applied.get(id);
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
        if destinations.is_empty() || self.refused.contains(id) {
            return (RuleState::Pending, None);
        }
        for address in destinations {
            let cause = match self.outside.system.kernel.route_interface(address) {
                Ok(interface) if interface == tunnel.interface => continue,
                Ok(interface) => Cause::OtherInterface { address, interface },
                Err(_) => Cause::NoRoute { address },
            };
            broken.insert(id.clone());
            return (RuleState::Error, Some(cause));
        }
        (RuleState::ViaVpn, None)
    }
}
