//! What users see: the state of every rule and VPN.

use std::{collections::BTreeSet, net::IpAddr};

use ipnet::IpNet;
use splitway_core::{Issue, RoutePlan, Rule, Target, VpnId};
use tokio::time::Instant;

use super::{
    RuleState, RuleView, Snapshot, VpnView,
    engine::{Engine, REPAIR, SETTLE},
};

impl Engine {
    pub(super) fn publish(&mut self, plan: &RoutePlan) {
        let mut broken = BTreeSet::new();
        let rules = self.config.rules.iter().map(|rule| {
            let (state, detail) = self.rule_state(rule, plan, &mut broken);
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
                detail,
                addresses,
            }
        });
        let rules = rules.collect();
        let vpns = self.vpns.iter().map(|(id, vpn)| VpnView {
            id: id.clone(),
            name: vpn.name.clone(),
            config: vpn.config,
            health: vpn.view(),
            interface: vpn.tunnel().map(|tunnel| tunnel.interface.clone()),
            pushed: vpn.tunnel().map_or_default(|tunnel| tunnel.pushed.clone()),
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

    /// Puts back routes the kernel no longer has.
    fn repair(&mut self, broken: &BTreeSet<VpnId>) {
        let now = Instant::now();
        for id in broken {
            let Some(vpn) = self.vpns.get_mut(id) else {
                continue;
            };
            if vpn.next_repair <= now {
                vpn.next_repair = now + REPAIR;
                if let Some(applied) = self.state.applied.get_mut(id) {
                    applied.routes.clear();
                }
                self.sync_in(SETTLE);
            }
        }
    }

    fn rule_state(
        &self,
        rule: &Rule,
        plan: &RoutePlan,
        broken: &mut BTreeSet<VpnId>,
    ) -> (RuleState, Option<String>) {
        if !rule.enabled {
            return (RuleState::Disabled, None);
        }
        match plan.issues.get(&rule.id) {
            Some(Issue::Conflict { winner }) => {
                let winner = self.config.rules.iter().find(|r| r.id == *winner);
                let detail = winner.map(|winner| {
                    let vpn = self
                        .vpns
                        .get(&winner.vpn)
                        .map_or("another VPN", |vpn| &vpn.name);
                    format!(
                        "{} already sends the same addresses through {vpn}",
                        winner.target
                    )
                });
                return (RuleState::Conflict, detail);
            }
            Some(Issue::LimitReached) => {
                let detail = "this VPN has reached its limit of 1000 addresses";
                return (RuleState::Error, Some(detail.to_owned()));
            }
            Some(Issue::UnsafeAddress(ip)) => {
                let detail = format!("it resolves to {ip}, which must stay on the local network");
                return (RuleState::Error, Some(detail));
            }
            Some(Issue::ShadowedByTailscale { exit_node }) => {
                let detail = exit_node.as_ref().map_or_else(
                    || "Tailscale already routes or resolves it".to_owned(),
                    |node| format!("Tailscale sends all traffic through {node}"),
                );
                return (RuleState::Shadowed, Some(detail));
            }
            None => {}
        }
        let Some(vpn) = self.vpns.get(&rule.vpn) else {
            return (
                RuleState::Error,
                Some("its VPN no longer exists".to_owned()),
            );
        };
        let (true, Some(tunnel)) = (vpn.is_healthy(), vpn.tunnel()) else {
            return (RuleState::Direct, None);
        };
        let destinations: Vec<IpAddr> = match &rule.target {
            // Part of a range can belong to another VPN, so ask about a part that is ours.
            Target::Net(range) => {
                let applied = self.state.applied.get(&rule.vpn);
                let routes = applied.into_iter().flat_map(|applied| &applied.routes);
                let pushed = tunnel.pushed.iter();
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
        for ip in destinations {
            match self.outside.system.kernel.route_interface(ip) {
                Ok(interface) if interface == tunnel.interface => {}
                Ok(interface) => {
                    broken.insert(rule.vpn.clone());
                    return (
                        RuleState::Error,
                        Some(format!("{ip} leaves through {interface}")),
                    );
                }
                Err(error) => {
                    broken.insert(rule.vpn.clone());
                    return (
                        RuleState::Error,
                        Some(format!("{ip} has no route: {error}")),
                    );
                }
            }
        }
        (RuleState::ViaVpn, None)
    }
}
