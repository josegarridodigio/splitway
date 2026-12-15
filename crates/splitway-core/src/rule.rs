//! The ordered list of rules and the checks a new rule must pass.

use std::net::IpAddr;

use ipnet::IpNet;
use serde::{Deserialize, Serialize};

use crate::{DomainName, Target};

/// The UUID of a NetworkManager VPN profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VpnId(pub String);

/// An account Tailscale is logged in to, by the id Tailscale gave it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TsProfileId(pub String);

/// What carries the destination of a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Via {
    Vpn(VpnId),
    /// Tailscale routes by itself. Splitway sees that this account is in use.
    Tailscale(TsProfileId),
}

impl Via {
    pub fn vpn(&self) -> Option<&VpnId> {
        match self {
            Self::Vpn(id) => Some(id),
            Self::Tailscale(_) => None,
        }
    }

    pub fn tailscale(&self) -> Option<&TsProfileId> {
        match self {
            Self::Vpn(_) => None,
            Self::Tailscale(id) => Some(id),
        }
    }
}

impl From<VpnId> for Via {
    fn from(id: VpnId) -> Self {
        Self::Vpn(id)
    }
}

impl From<TsProfileId> for Via {
    fn from(id: TsProfileId) -> Self {
        Self::Tailscale(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RuleId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: RuleId,
    pub target: Target,
    pub via: Via,
    pub enabled: bool,
}

/// The local addressing a rule must not break.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalNet {
    pub gateways: Vec<IpAddr>,
    pub vpn_servers: Vec<IpAddr>,
    pub subnets: Vec<IpNet>,
    /// Present when Tailscale is installed.
    pub tailscale: Option<TailscaleNet>,
}

/// What Tailscale takes for itself. Its routes outrank Splitway's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailscaleNet {
    /// Subnets that other devices of the active profile announce.
    pub routes: Vec<IpNet>,
    /// Domains the active profile resolves by itself.
    pub dns: Vec<DomainName>,
    /// The device all traffic goes through, if one was chosen.
    pub exit_node: Option<String>,
}

impl TailscaleNet {
    /// Whether Tailscale routes the whole range by itself.
    pub(crate) fn takes(&self, range: &IpNet) -> bool {
        is_tailscale_range(range) || self.routes.iter().any(|own| own.contains(range))
    }
}

/// The addresses Tailscale gives to devices and services.
fn is_tailscale_range(range: &IpNet) -> bool {
    let fixed = ["100.64.0.0/10", "fd7a:115c:a1e0::/48"];
    fixed
        .iter()
        .any(|own| own.parse().is_ok_and(|own: IpNet| own.contains(range)))
}

/// Something worth telling the user about a rule that was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    OverlapsLocalSubnet(IpNet),
    /// Nobody asks for the name of an address, so nothing turns Tailscale on.
    NotOnDemand,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("invalid target: {0}")]
    Invalid(String),
    #[error("this target cannot be routed: {0}")]
    Forbidden(&'static str),
    #[error("only Tailscale reaches this target")]
    OnlyTailscale,
    #[error("Tailscale chooses its own ranges")]
    TailscaleRange,
    #[error("this target is already in the list")]
    Duplicate(RuleId),
}

/// Rules in the order the user gave them. Order breaks ties between rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    rules: Vec<Rule>,
    /// Highest id ever given out, so an undone removal never clashes.
    last_id: u64,
}

impl RuleSet {
    /// Appends a rule.
    ///
    /// # Errors
    /// The target is forbidden or already listed.
    pub fn add(
        &mut self,
        target: Target,
        via: impl Into<Via>,
        net: &LocalNet,
    ) -> Result<(RuleId, Vec<Warning>), RuleError> {
        let via = via.into();
        let by_tailscale = via.tailscale().is_some();
        if let Some(existing) = self.rules.iter().find(|r| r.target == target) {
            return Err(RuleError::Duplicate(existing.id));
        }
        let mut warnings = Vec::new();
        if let Target::Domain(name) | Target::Wildcard(name) = &target
            && net.tailscale.is_some()
            && !by_tailscale
            && is_within(name, "ts.net")
        {
            return Err(RuleError::OnlyTailscale);
        }
        if let Target::Net(range) = &target {
            if by_tailscale && range.prefix_len() < range.max_prefix_len() {
                return Err(RuleError::TailscaleRange);
            }
            if !by_tailscale && net.tailscale.is_some() && is_tailscale_range(range) {
                return Err(RuleError::OnlyTailscale);
            }
            let reason = if by_tailscale {
                // Its own addresses are the point here.
                let tailscale = None;
                forbidden(
                    range,
                    &LocalNet {
                        tailscale,
                        ..net.clone()
                    },
                )
            } else {
                forbidden(range, net)
            };
            if let Some(reason) = reason {
                return Err(RuleError::Forbidden(reason));
            }
            if by_tailscale {
                warnings.push(Warning::NotOnDemand);
            }
            warnings.extend(
                net.subnets
                    .iter()
                    .filter(|subnet| overlaps(subnet, range))
                    .map(|subnet| Warning::OverlapsLocalSubnet(*subnet)),
            );
        }
        self.last_id += 1;
        let id = RuleId(self.last_id);
        self.rules.push(Rule {
            id,
            target,
            via,
            enabled: true,
        });
        Ok((id, warnings))
    }

    /// Appends a saved rule, keeping its id.
    pub(crate) fn load(&mut self, rule: Rule) -> Result<(), RuleError> {
        if let Some(r) = self
            .rules
            .iter()
            .find(|r| r.target == rule.target || r.id == rule.id)
        {
            return Err(RuleError::Duplicate(r.id));
        }
        if let Target::Net(range) = &rule.target
            && let Some(reason) = forbidden(range, &LocalNet::default())
        {
            return Err(RuleError::Forbidden(reason));
        }
        self.last_id = self.last_id.max(rule.id.0);
        self.rules.push(rule);
        Ok(())
    }

    /// The list as it would be with these rules instead. A rule that stays
    /// keeps its id, and so what is known about it.
    ///
    /// # Errors
    /// One of the targets is forbidden or repeated. It comes with the error.
    pub fn replaced(
        &self,
        rules: Vec<(Target, Via, bool)>,
        net: &LocalNet,
    ) -> Result<(Self, Vec<Warning>), (Target, RuleError)> {
        let mut new = Self {
            rules: Vec::new(),
            last_id: self.last_id,
        };
        let mut all_warnings = Vec::new();
        for (target, via, enabled) in rules {
            let added = new.add(target.clone(), via.clone(), net);
            let (id, warnings) = added.map_err(|error| (target.clone(), error))?;
            all_warnings.extend(warnings);
            let kept = self
                .rules
                .iter()
                .find(|r| r.target == target && r.via == via);
            if let Some(rule) = new.rules.iter_mut().find(|rule| rule.id == id) {
                rule.id = kept.map_or(id, |kept| kept.id);
                rule.enabled = enabled;
            }
        }
        if new.rules == self.rules {
            new.last_id = self.last_id;
        }
        Ok((new, all_warnings))
    }

    /// Takes a rule out, with the position [`RuleSet::restore`] needs.
    pub fn remove(&mut self, id: RuleId) -> Option<(usize, Rule)> {
        let index = self.rules.iter().position(|r| r.id == id)?;
        Some((index, self.rules.remove(index)))
    }

    /// Puts a removed rule back where it was.
    pub fn restore(&mut self, index: usize, rule: Rule) {
        self.last_id = self.last_id.max(rule.id.0);
        self.rules.insert(index.min(self.rules.len()), rule);
    }

    /// Returns whether the rule exists.
    pub fn set_enabled(&mut self, id: RuleId, enabled: bool) -> bool {
        let rule = self.rules.iter_mut().find(|r| r.id == id);
        rule.map(|r| r.enabled = enabled).is_some()
    }

    /// A rule that is turned on.
    pub fn enabled(&self, id: RuleId) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.id == id && rule.enabled)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter()
    }
}

/// Whether `name` is `domain` or one of its subdomains.
pub fn is_within(name: &DomainName, domain: &str) -> bool {
    let rest = name.as_str().strip_suffix(domain);
    rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

pub(crate) fn overlaps(a: &IpNet, b: &IpNet) -> bool {
    a.contains(b) || b.contains(a)
}

/// Why a range must never be routed through a VPN, if it must not.
pub(crate) fn forbidden(range: &IpNet, net: &LocalNet) -> Option<&'static str> {
    const RESERVED: [(&str, &str); 9] = [
        ("0.0.0.0/8", "it is not a destination"),
        ("127.0.0.0/8", "it is this computer"),
        ("169.254.0.0/16", "it is a link-local range"),
        ("224.0.0.0/4", "it is a multicast range"),
        ("255.255.255.255/32", "it is the broadcast address"),
        ("::/128", "it is not a destination"),
        ("::1/128", "it is this computer"),
        ("fe80::/10", "it is a link-local range"),
        ("ff00::/8", "it is a multicast range"),
    ];
    if range.prefix_len() == 0 {
        return Some("it is the whole internet");
    }
    let reserved = RESERVED.iter().find(|(reserved, _)| {
        reserved
            .parse()
            .is_ok_and(|reserved: IpNet| overlaps(&reserved, range))
    });
    if let Some((_, reason)) = reserved {
        return Some(reason);
    }
    if net.tailscale.is_some() && is_tailscale_range(range) {
        return Some("it belongs to Tailscale");
    }
    if net.gateways.iter().any(|ip| range.contains(ip)) {
        return Some("it contains your router");
    }
    if net.vpn_servers.iter().any(|ip| range.contains(ip)) {
        return Some("it contains the VPN server");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vpn() -> VpnId {
        VpnId("office".into())
    }

    fn add(
        set: &mut RuleSet,
        target: &str,
        net: &LocalNet,
    ) -> Result<(RuleId, Vec<Warning>), RuleError> {
        set.add(target.parse()?, vpn(), net)
    }

    fn targets(set: &RuleSet) -> Vec<String> {
        set.iter().map(|r| r.target.to_string()).collect()
    }

    #[test]
    fn forbids_dangerous_ranges() {
        let net = LocalNet {
            gateways: vec!["192.0.2.1".parse().unwrap()],
            vpn_servers: vec!["203.0.113.9".parse().unwrap()],
            ..LocalNet::default()
        };
        for target in [
            "0.0.0.0/0",
            "::/0",
            "0.0.0.0/1",
            "127.0.0.1",
            "126.0.0.0/7",
            "::1",
            "224.0.0.1",
            "ff02::1",
            "0.0.0.0",
            "255.255.255.255",
            "169.254.1.1",
            "fe80::1",
            "192.0.2.1",
            "192.0.2.0/24",
            "203.0.113.0/24",
        ] {
            let result = add(&mut RuleSet::default(), target, &net);
            assert!(
                matches!(result, Err(RuleError::Forbidden(_))),
                "{target} gave {result:?}"
            );
        }
        assert!(add(&mut RuleSet::default(), "192.0.2.2", &net).is_ok());
    }

    #[test]
    fn refuses_tailscale_ranges_when_it_is_installed() {
        let with = LocalNet {
            tailscale: Some(TailscaleNet::default()),
            ..LocalNet::default()
        };
        for target in [
            "100.64.0.0/10",
            "100.100.100.100",
            "fd7a:115c:a1e0::1",
            "host.tail0000.ts.net",
            "*.ts.net",
        ] {
            let result = add(&mut RuleSet::default(), target, &with);
            assert!(
                matches!(result, Err(RuleError::OnlyTailscale)),
                "{target} gave {result:?}"
            );
            assert!(add(&mut RuleSet::default(), target, &LocalNet::default()).is_ok());
        }
        assert!(add(&mut RuleSet::default(), "notts.net", &with).is_ok());
    }

    #[test]
    fn warns_on_lan_overlap() {
        let subnet: IpNet = "198.51.100.0/24".parse().unwrap();
        let net = LocalNet {
            subnets: vec![subnet],
            ..LocalNet::default()
        };
        let (_, warnings) = add(&mut RuleSet::default(), "198.51.100.7", &net).unwrap();
        assert_eq!(warnings, [Warning::OverlapsLocalSubnet(subnet)]);
        let (_, warnings) = add(&mut RuleSet::default(), "203.0.113.7", &net).unwrap();
        assert_eq!(warnings, []);
    }

    #[test]
    fn duplicate_is_reported_once() {
        let mut set = RuleSet::default();
        let net = LocalNet::default();
        let (id, _) = add(&mut set, "build.example.com", &net).unwrap();
        assert_eq!(
            add(&mut set, "https://BUILD.example.com/", &net),
            Err(RuleError::Duplicate(id))
        );
        assert!(add(&mut set, "*.build.example.com", &net).is_ok());
        assert_eq!(targets(&set), ["build.example.com", "*.build.example.com"]);
    }

    #[test]
    fn restore_keeps_order() {
        let mut set = RuleSet::default();
        let net = LocalNet::default();
        for t in ["a.example.com", "b.example.com", "c.example.com"] {
            add(&mut set, t, &net).unwrap();
        }
        let second = set.iter().nth(1).unwrap().id;
        let (index, rule) = set.remove(second).unwrap();
        assert_eq!(targets(&set), ["a.example.com", "c.example.com"]);
        set.restore(index, rule);
        assert_eq!(
            targets(&set),
            ["a.example.com", "b.example.com", "c.example.com"]
        );
        assert_eq!(set.remove(RuleId(999)), None);
    }

    #[test]
    fn ids_are_not_reused_after_undoable_removal() {
        let mut set = RuleSet::default();
        let net = LocalNet::default();
        let (last, _) = add(&mut set, "a.example.com", &net).unwrap();
        let (index, rule) = set.remove(last).unwrap();
        let (new, _) = add(&mut set, "b.example.com", &net).unwrap();
        assert_ne!(new, last);
        set.restore(index, rule);
        assert_eq!(targets(&set), ["a.example.com", "b.example.com"]);
    }

    #[test]
    fn replacing_keeps_the_ids_of_rules_that_stay() {
        let mut set = RuleSet::default();
        let net = LocalNet::default();
        for t in ["a.example.com", "b.example.com"] {
            add(&mut set, t, &net).unwrap();
        }
        let of = |list: &[(&str, bool)]| {
            list.iter()
                .map(|(t, on)| (t.parse().unwrap(), vpn().into(), *on))
                .collect::<Vec<_>>()
        };
        let same = set.replaced(
            of(&[("a.example.com", true), ("b.example.com", true)]),
            &net,
        );
        assert_eq!(same.unwrap().0, set);
        let list = of(&[("c.example.com", true), ("b.example.com", false)]);
        let (new, _) = set.replaced(list, &net).unwrap();
        assert_eq!(targets(&new), ["c.example.com", "b.example.com"]);
        let ids: Vec<u64> = new.iter().map(|rule| rule.id.0).collect();
        assert_eq!(ids[1], 2);
        assert!(ids[0] > 2);
        assert!(!new.iter().nth(1).unwrap().enabled);
        let list = of(&[("a.example.com", true), ("a.example.com", true)]);
        assert!(matches!(
            set.replaced(list, &net),
            Err((_, RuleError::Duplicate(_)))
        ));
    }

    #[test]
    fn rules_can_be_disabled() {
        let mut set = RuleSet::default();
        let (id, _) = add(&mut set, "a.example.com", &LocalNet::default()).unwrap();
        assert!(set.iter().all(|r| r.enabled));
        assert!(set.set_enabled(id, false));
        assert!(set.iter().all(|r| !r.enabled));
        assert!(!set.set_enabled(RuleId(999), false));
    }

    #[test]
    fn tailscale_rules_take_names_and_single_addresses() {
        let net = LocalNet {
            tailscale: Some(TailscaleNet::default()),
            gateways: vec![[192, 0, 2, 1].into()],
            ..LocalNet::default()
        };
        let mut rules = RuleSet::default();
        let mut add = |target: &str| {
            let home = TsProfileId("home".into());
            rules.add(target.parse().unwrap(), home, &net)
        };
        assert_eq!(add("host.example.ts.net").unwrap().1, []);
        assert_eq!(add("*.example.com").unwrap().1, []);
        assert_eq!(add("100.64.0.9").unwrap().1, [Warning::NotOnDemand]);
        for range in ["100.64.0.0/16", "203.0.113.0/24"] {
            assert_eq!(add(range), Err(RuleError::TailscaleRange));
        }
        for refused in ["192.0.2.1", "127.0.0.1"] {
            assert!(
                matches!(add(refused), Err(RuleError::Forbidden(_))),
                "{refused}"
            );
        }
        // A destination has one way out.
        let office = VpnId("office".into());
        let again = rules.add("*.example.com".parse().unwrap(), office, &net);
        assert!(matches!(again, Err(RuleError::Duplicate(_))));
    }
}
