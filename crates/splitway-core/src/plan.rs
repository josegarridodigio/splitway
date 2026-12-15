//! The routes each VPN should carry.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use ipnet::IpNet;

use crate::{Learned, LocalNet, RuleId, RuleSet, Target, VpnId, rule::forbidden};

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
}

/// Computes the routes of every VPN. Earlier rules win equal prefixes.
pub fn plan(rules: &RuleSet, learned: &Learned, net: &LocalNet) -> RoutePlan {
    let mut plan = RoutePlan::default();
    let mut owners: BTreeMap<IpNet, (&VpnId, RuleId)> = BTreeMap::new();
    for rule in rules.iter().filter(|rule| rule.enabled) {
        let prefixes: Vec<IpNet> = match &rule.target {
            Target::Net(range) => vec![*range],
            Target::Domain(_) | Target::Wildcard(_) => {
                learned.addresses(rule.id).map(IpNet::from).collect()
            }
        };
        for prefix in prefixes {
            let issue = if forbidden(&prefix, net).is_some() {
                Some(Issue::UnsafeAddress(prefix.addr()))
            } else if let Some((vpn, winner)) = owners.get(&prefix) {
                (*vpn != &rule.vpn).then_some(Issue::Conflict { winner: *winner })
            } else {
                let routes = plan.routes.entry(rule.vpn.clone()).or_default();
                if routes.len() < MAX_ROUTES_PER_VPN {
                    routes.insert(prefix);
                    owners.insert(prefix, (&rule.vpn, rule.id));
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
    }
}
