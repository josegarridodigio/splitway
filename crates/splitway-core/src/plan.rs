//! The routes each VPN should carry.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use ipnet::IpNet;

use crate::{
    Learned, LocalNet, RuleId, RuleSet, TailscaleNet, Target, VpnId,
    rule::{forbidden, is_within, overlaps},
};

pub const MAX_ROUTES_PER_VPN: usize = 1000;

/// What every VPN should carry while it is healthy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoutePlan {
    pub routes: BTreeMap<VpnId, BTreeSet<IpNet>>,
    pub issues: BTreeMap<RuleId, Issue>,
}

/// Why a rule is not fully routed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    /// An earlier rule sends the same addresses to another VPN.
    Conflict {
        winner: RuleId,
    },
    LimitReached,
    /// The domain resolves to an address that must never be routed.
    UnsafeAddress(IpAddr),
    /// Tailscale takes this destination first. With an exit node, it takes all.
    ShadowedByTailscale {
        exit_node: Option<String>,
    },
}

/// Computes the routes of every VPN. Earlier rules win equal prefixes.
pub fn plan(rules: &RuleSet, learned: &Learned, net: &LocalNet) -> RoutePlan {
    let mut plan = RoutePlan::default();
    let mut owners: BTreeMap<IpNet, (&VpnId, RuleId)> = BTreeMap::new();
    for rule in rules.iter().filter(|rule| rule.enabled) {
        // Tailscale routes the others by itself.
        let Some(vpn) = rule.via.vpn() else { continue };
        let prefixes: Vec<IpNet> = match &rule.target {
            Target::Net(range) => vec![*range],
            Target::Domain(_) | Target::Wildcard(_) => {
                learned.addresses(rule.id).map(IpNet::from).collect()
            }
        };
        if let Some(tailscale) = &net.tailscale
            && (tailscale.exit_node.is_some() || resolves_first(tailscale, &rule.target))
        {
            plan.issues.insert(rule.id, shadowed(tailscale));
        }
        for prefix in prefixes {
            let taken = net
                .tailscale
                .as_ref()
                .filter(|tailscale| tailscale.takes(&prefix));
            let issue = if let Some(tailscale) = taken {
                Some(shadowed(tailscale))
            } else if forbidden(&prefix, net).is_some() {
                Some(Issue::UnsafeAddress(prefix.addr()))
            } else if let Some((owner, winner)) = owners.get(&prefix) {
                (*owner != vpn).then_some(Issue::Conflict { winner: *winner })
            } else {
                let routes = plan.routes.entry(vpn.clone()).or_default();
                if routes.len() < MAX_ROUTES_PER_VPN {
                    routes.insert(prefix);
                    owners.insert(prefix, (vpn, rule.id));
                    None
                } else {
                    Some(Issue::LimitReached)
                }
            };
            if let Some(issue) = issue {
                plan.issues.entry(rule.id).or_insert(issue);
            }
        }
    }
    plan
}

fn shadowed(tailscale: &TailscaleNet) -> Issue {
    Issue::ShadowedByTailscale {
        exit_node: tailscale.exit_node.clone(),
    }
}

/// Whether Tailscale answers for names of this target. The longest domain
/// wins, so names below its own still reach us.
fn resolves_first(tailscale: &TailscaleNet, target: &Target) -> bool {
    tailscale.dns.iter().any(|own| match target {
        Target::Domain(name) => name == own,
        Target::Wildcard(base) => is_within(own, base.as_str()),
        Target::Net(_) => false,
    })
}

/// The routes to apply now, given which VPNs are healthy.
///
/// A destination whose VPN is down must go out directly. If a healthy VPN
/// carries a wider range around it, that range is split to leave it out.
pub fn effective(plan: &RoutePlan, healthy: &BTreeSet<VpnId>) -> BTreeMap<VpnId, BTreeSet<IpNet>> {
    let owned = || {
        plan.routes
            .iter()
            .flat_map(|(vpn, nets)| nets.iter().map(move |n| (vpn, n)))
    };
    let split = |vpn: &VpnId, range: &IpNet| {
        // Only narrower prefixes win over a range, so only they can need a hole.
        let inside: Vec<_> = owned()
            .filter(|(v, n)| *v != vpn && *n != range && range.contains(*n))
            .collect();
        // The pieces of a split range are narrower than the range was, so they
        // must also stay clear of the healthy VPNs they used to lose to.
        let holes = if inside.iter().all(|(v, _)| healthy.contains(*v)) {
            Vec::new()
        } else {
            inside.into_iter().map(|(_, n)| *n).collect()
        };
        let mut pieces = BTreeSet::new();
        leave_out(*range, &holes, &mut pieces);
        pieces
    };
    plan.routes
        .iter()
        .filter(|(vpn, _)| healthy.contains(*vpn))
        .map(|(vpn, nets)| {
            (
                vpn.clone(),
                nets.iter().flat_map(|net| split(vpn, net)).collect(),
            )
        })
        .collect()
}

/// Adds to `out` the fewest prefixes that cover `range` except `holes`.
fn leave_out(range: IpNet, holes: &[IpNet], out: &mut BTreeSet<IpNet>) {
    if holes.is_empty() {
        out.insert(range);
        return;
    }
    if holes.iter().any(|hole| hole.contains(&range)) {
        return;
    }
    // A hole is strictly inside, so the range has at least two halves.
    for half in range.subnets(range.prefix_len() + 1).into_iter().flatten() {
        let inside: Vec<IpNet> = holes
            .iter()
            .filter(|h| overlaps(&half, h))
            .copied()
            .collect();
        leave_out(half, &inside, out);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use proptest::prelude::*;

    use super::*;

    struct Setup {
        rules: RuleSet,
        learned: Learned,
        net: LocalNet,
    }

    impl Setup {
        fn new(rules: &[(&str, &str)]) -> Self {
            let mut set = RuleSet::default();
            for (target, vpn) in rules {
                set.add(
                    target.parse().unwrap(),
                    VpnId((*vpn).into()),
                    &LocalNet::default(),
                )
                .unwrap();
            }
            Self {
                rules: set,
                learned: Learned::default(),
                net: LocalNet::default(),
            }
        }

        fn id(&self, index: usize) -> RuleId {
            self.rules.iter().nth(index).unwrap().id
        }

        fn learn(&mut self, index: usize, ip: impl Into<IpAddr>) {
            self.learned.observe(
                self.id(index),
                ip.into(),
                Duration::ZERO,
                SystemTime::UNIX_EPOCH,
            );
        }

        fn plan(&self) -> RoutePlan {
            plan(&self.rules, &self.learned, &self.net)
        }
    }

    fn routes(plan: &RoutePlan, vpn: &str) -> Vec<String> {
        plan.routes
            .get(&VpnId(vpn.into()))
            .into_iter()
            .flatten()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn plans_ranges_and_learned_addresses() {
        let mut s = Setup::new(&[
            ("198.51.100.0/24", "a"),
            ("*.example.com", "a"),
            ("off.example.com", "a"),
        ]);
        s.learn(1, [203, 0, 113, 10]);
        s.learn(2, [203, 0, 113, 11]);
        let off = s.id(2);
        s.rules.set_enabled(off, false);
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["198.51.100.0/24", "203.0.113.10/32"]);
        assert_eq!(plan.issues, BTreeMap::new());
    }

    fn tailscale(routes: &[&str], dns: &[&str]) -> TailscaleNet {
        TailscaleNet {
            routes: routes.iter().map(|r| r.parse().unwrap()).collect(),
            dns: dns.iter().map(|d| d.parse().unwrap()).collect(),
            exit_node: None,
        }
    }

    #[test]
    fn rule_inside_active_tailscale_routes_is_shadowed() {
        let mut s = Setup::new(&[
            ("203.0.113.0/25", "a"),
            ("198.51.100.0/24", "a"),
            ("a.example.com", "a"),
        ]);
        s.learn(2, [203, 0, 113, 9]);
        s.learn(2, [192, 0, 2, 9]);
        s.net.tailscale = Some(tailscale(&["203.0.113.0/24"], &[]));
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["192.0.2.9/32", "198.51.100.0/24"]);
        let shadowed = Issue::ShadowedByTailscale { exit_node: None };
        assert_eq!(
            plan.issues,
            BTreeMap::from([(s.id(0), shadowed.clone()), (s.id(2), shadowed)])
        );
    }

    #[test]
    fn names_tailscale_resolves_are_shadowed() {
        let mut s = Setup::new(&[
            ("corp.example.com", "a"),
            ("*.example.com", "a"),
            ("*.deep.corp.example.com", "a"),
            ("example.com", "a"),
        ]);
        s.net.tailscale = Some(tailscale(&[], &["corp.example.com"]));
        let issues: Vec<RuleId> = s.plan().issues.into_keys().collect();
        // More specific names than Tailscale's still reach us, and so does the parent.
        assert_eq!(issues, [s.id(0), s.id(1)]);
    }

    #[test]
    fn exit_node_shadows_every_rule_but_keeps_the_plan() {
        let mut s = Setup::new(&[("203.0.113.7", "a"), ("a.example.com", "b")]);
        let mut net = tailscale(&[], &[]);
        net.exit_node = Some("server".into());
        s.net.tailscale = Some(net);
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["203.0.113.7/32"]);
        let shadowed = Issue::ShadowedByTailscale {
            exit_node: Some("server".into()),
        };
        assert_eq!(
            plan.issues,
            BTreeMap::from([(s.id(0), shadowed.clone()), (s.id(1), shadowed)])
        );
    }

    #[test]
    fn host_route_beats_range_across_vpns() {
        let mut s = Setup::new(&[("203.0.113.0/24", "b"), ("build.example.com", "a")]);
        s.learn(1, [203, 0, 113, 10]);
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["203.0.113.10/32"]);
        assert_eq!(routes(&plan, "b"), ["203.0.113.0/24"]);
        assert_eq!(plan.issues, BTreeMap::new());
    }

    #[test]
    fn equal_prefix_conflict_goes_to_earlier_rule() {
        let mut s = Setup::new(&[
            ("a.example.com", "a"),
            ("b.example.com", "b"),
            ("c.example.com", "a"),
        ]);
        for index in 0..3 {
            s.learn(index, [203, 0, 113, 10]);
        }
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["203.0.113.10/32"]);
        assert_eq!(routes(&plan, "b"), [""; 0]);
        assert_eq!(
            plan.issues,
            BTreeMap::from([(s.id(1), Issue::Conflict { winner: s.id(0) })])
        );
    }

    #[test]
    fn limit_is_1000_per_vpn() {
        let mut s = Setup::new(&[("*.example.com", "a"), ("198.51.100.1", "b")]);
        for n in (0..=1000u32).rev() {
            s.learn(0, std::net::Ipv4Addr::from(0xCB00_0000 + n));
        }
        let plan = s.plan();
        assert_eq!(routes(&plan, "a").len(), 1000);
        // The newest address is the one refused, not the one that sorts last.
        assert!(!routes(&plan, "a").contains(&"203.0.0.0/32".to_owned()));
        assert_eq!(routes(&plan, "b").len(), 1);
        assert_eq!(
            plan.issues,
            BTreeMap::from([(s.id(0), Issue::LimitReached)])
        );
    }

    #[test]
    fn domain_resolving_to_gateway_is_not_routed() {
        let mut s = Setup::new(&[("a.example.com", "a")]);
        s.net.gateways.push([192, 0, 2, 1].into());
        s.learn(0, [192, 0, 2, 1]);
        s.learn(0, [203, 0, 113, 10]);
        let plan = s.plan();
        assert_eq!(routes(&plan, "a"), ["203.0.113.10/32"]);
        assert_eq!(
            plan.issues,
            BTreeMap::from([(s.id(0), Issue::UnsafeAddress([192, 0, 2, 1].into()))])
        );
    }

    fn planned(routes: &[(&str, &[&str])]) -> RoutePlan {
        let routes = routes
            .iter()
            .map(|(vpn, nets)| {
                (
                    VpnId((*vpn).into()),
                    nets.iter().map(|n| n.parse().unwrap()).collect(),
                )
            })
            .collect();
        RoutePlan {
            routes,
            issues: BTreeMap::new(),
        }
    }

    fn applied(plan: &RoutePlan, healthy: &[&str]) -> RoutePlan {
        let healthy = healthy.iter().map(|v| VpnId((*v).into())).collect();
        RoutePlan {
            routes: effective(plan, &healthy),
            issues: BTreeMap::new(),
        }
    }

    #[test]
    fn down_vpn_leaves_a_hole_in_wider_ranges() {
        let plan = planned(&[("a", &["203.0.113.10/32"]), ("b", &["203.0.113.0/24"])]);
        let now = applied(&plan, &["b"]);
        assert_eq!(routes(&now, "a"), [""; 0]);
        assert_eq!(
            routes(&now, "b"),
            [
                "203.0.113.0/29",
                "203.0.113.8/31",
                "203.0.113.11/32",
                "203.0.113.12/30",
                "203.0.113.16/28",
                "203.0.113.32/27",
                "203.0.113.64/26",
                "203.0.113.128/25",
            ]
        );
    }

    #[test]
    fn ipv6_ranges_are_split_too() {
        let plan = planned(&[("a", &["2001:db8::1/128"]), ("b", &["2001:db8::/126"])]);
        assert_eq!(
            routes(&applied(&plan, &["b"]), "b"),
            ["2001:db8::/128", "2001:db8::2/127"]
        );
    }

    #[test]
    fn narrower_healthy_routes_survive_inside_a_hole() {
        let plan = planned(&[
            ("a", &["203.0.113.0/25"]),
            ("b", &["203.0.113.0/24", "203.0.113.10/32"]),
        ]);
        assert_eq!(
            routes(&applied(&plan, &["b"]), "b"),
            ["203.0.113.10/32", "203.0.113.128/25"]
        );
    }

    #[test]
    fn split_pieces_do_not_take_over_a_third_vpn() {
        let plan = planned(&[
            ("a", &["203.0.113.10/32"]),
            ("b", &["203.0.113.0/24"]),
            ("c", &["203.0.113.0/25"]),
        ]);
        let now = applied(&plan, &["b", "c"]);
        assert_eq!(routes(&now, "b"), ["203.0.113.128/25"]);
        assert_eq!(routes(&now, "c").len(), 7);
    }

    #[test]
    fn nothing_changes_when_all_are_healthy() {
        let plan = planned(&[("a", &["203.0.113.10/32"]), ("b", &["203.0.113.0/24"])]);
        assert_eq!(applied(&plan, &["a", "b"]), plan);
        assert_eq!(applied(&plan, &[]).routes, BTreeMap::new());
    }

    proptest! {
        #[test]
        fn no_prefix_belongs_to_two_vpns(seen in proptest::collection::vec((0usize..4, 0u8..8), 0..40)) {
            let mut s = Setup::new(&[("a.example.com", "a"), ("b.example.com", "b"), ("*.example.com", "c"), ("203.0.113.1", "b")]);
            for (rule, last) in seen {
                s.learn(rule, [203, 0, 113, last]);
            }
            let plan = s.plan();
            let total: usize = plan.routes.values().map(BTreeSet::len).sum();
            let distinct: BTreeSet<_> = plan.routes.values().flatten().collect();
            prop_assert_eq!(total, distinct.len());
        }

        /// Longest prefix wins in the plan; the result must agree with that winner,
        /// or with nobody when the winner is down.
        #[test]
        fn each_address_follows_its_winner_or_goes_direct(
            nets in proptest::collection::btree_map((0u8..64, 26u8..=32), 0usize..3, 0..12),
            healthy in proptest::collection::btree_set(0usize..3, 0..=3),
        ) {
            let vpn = |n: usize| VpnId(n.to_string());
            let mut plan = RoutePlan::default();
            let mut seen = BTreeSet::new();
            for ((last, len), owner) in nets {
                let net = IpNet::new([203, 0, 113, last].into(), len).unwrap().trunc();
                if seen.insert(net) {
                    plan.routes.entry(vpn(owner)).or_default().insert(net);
                }
            }
            let healthy: BTreeSet<VpnId> = healthy.into_iter().map(vpn).collect();
            let now = effective(&plan, &healthy);
            let winner = |routes: &BTreeMap<VpnId, BTreeSet<IpNet>>, ip: IpAddr| {
                let all = routes.iter().flat_map(|(v, nets)| nets.iter().map(move |n| (n, v)));
                all.filter(|(n, _)| n.contains(&ip)).max_by_key(|(n, _)| n.prefix_len()).map(|(_, v)| v.clone())
            };
            for last in 0..64u8 {
                let ip = IpAddr::from([203, 0, 113, last]);
                let expected = winner(&plan.routes, ip).filter(|v| healthy.contains(v));
                prop_assert_eq!(winner(&now, ip), expected, "address {}", ip);
            }
        }
    }
}
