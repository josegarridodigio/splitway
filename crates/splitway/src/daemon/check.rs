//! Where a destination goes, and why.

use std::net::IpAddr;

use splitway_api::{API, Check, Path, Probe};
use splitway_core::{RuleId, Target};

use super::{CommandError, Handle, RuleState, RuleView, Snapshot};

/// The interface Tailscale creates on Linux.
const TAILSCALE_INTERFACE: &str = "tailscale0";

impl Handle {
    /// Asks the kernel about a destination, resolving it first if it is a name.
    ///
    /// # Errors
    /// The destination is not one address or name.
    pub async fn check(&self, destination: &str) -> Result<Check, CommandError> {
        let invalid = |reason: String| CommandError::Invalid(format!("{destination:?}: {reason}"));
        let target: Target = destination.parse().map_err(|e| invalid(format!("{e}")))?;
        let (rule, addresses) = match &target {
            Target::Net(net) if net.prefix_len() == net.max_prefix_len() => {
                (self.rule_for_address(net.addr()), vec![net.addr()])
            }
            Target::Domain(name) => {
                // Through the responder, so a listed name ends up routed too.
                let addresses = self.resolver.lookup(name).await;
                (self.policy.rule_for(name), addresses)
            }
            _ => return Err(invalid("check one address or name at a time".to_owned())),
        };
        let snapshot = self.snapshot.borrow().clone();
        let rule = rule.and_then(|id| snapshot.rules.iter().find(|rule| rule.id == id));
        let kernel = &self.kernel;
        let probes: Vec<Probe> = addresses
            .into_iter()
            .map(|address| Probe {
                address,
                interface: kernel.route_interface(address).ok(),
            })
            .collect();
        let path = path(&probes, &snapshot);
        let through = probes.first().and_then(|probe| probe.interface.as_deref());
        let vpn = snapshot
            .vpns
            .iter()
            .find(|vpn| path == Path::Vpn && vpn.interface.as_deref() == through);
        Ok(Check {
            api: API,
            destination: target.to_string().trim_end_matches("/32").to_owned(),
            path,
            reason: reason(path, rule, vpn.map(|vpn| vpn.name.as_str()), &snapshot),
            rule: rule.map(|rule| rule.id.0),
            vpn: vpn.map(|vpn| vpn.name.clone()),
            addresses: probes,
        })
    }

    /// The rule that decides about an address: the narrowest range, or a
    /// domain that resolved to it.
    fn rule_for_address(&self, ip: IpAddr) -> Option<RuleId> {
        let snapshot = self.snapshot.borrow();
        let matching = snapshot
            .rules
            .iter()
            .filter(|rule| rule.enabled)
            .filter_map(|rule| {
                let prefix = match rule.target.parse() {
                    Ok(Target::Net(net)) if net.contains(&ip) => net.prefix_len(),
                    Ok(Target::Domain(_) | Target::Wildcard(_)) if rule.addresses.contains(&ip) => {
                        u8::MAX
                    }
                    _ => return None,
                };
                Some((prefix, rule.id))
            });
        // The first of the equals wins, as everywhere else.
        matching
            .reduce(|best, next| if next.0 > best.0 { next } else { best })
            .map(|(_, id)| id)
    }
}

fn path(probes: &[Probe], snapshot: &Snapshot) -> Path {
    let one = |probe: &Probe| {
        let Some(interface) = probe.interface.as_deref() else {
            return Path::Unreachable;
        };
        if snapshot
            .vpns
            .iter()
            .any(|vpn| vpn.interface.as_deref() == Some(interface))
        {
            Path::Vpn
        } else if snapshot.tailscale.is_some() && interface == TAILSCALE_INTERFACE {
            Path::Tailscale
        } else if snapshot.direct_interface.as_deref() == Some(interface) {
            Path::Direct
        } else {
            Path::Other
        }
    };
    let Some((first, rest)) = probes.split_first() else {
        return Path::Unreachable;
    };
    let same = rest.iter().all(|probe| probe.interface == first.interface);
    if same { one(first) } else { Path::Other }
}

fn reason(path: Path, rule: Option<&RuleView>, vpn: Option<&str>, all: &Snapshot) -> String {
    let because = rule.map(|rule| match (rule.state, &rule.cause) {
        (RuleState::ViaVpn, _) => format!("the rule {} says so", rule.target),
        (RuleState::Direct, _) => {
            let vpn = all.vpns.iter().find(|vpn| vpn.id == rule.vpn);
            let name = vpn.map_or("its VPN", |vpn| &vpn.name);
            let managed = vpn.is_some_and(|vpn| vpn.config.managed);
            let why = if managed {
                "is not connected"
            } else {
                "is not managed by Splitway"
            };
            format!("the rule {} wants {name}, which {why}", rule.target)
        }
        (_, Some(cause)) => format!("the rule {} does not apply: {cause}", rule.target),
        (_, None) => format!("the rule {} is not in place yet", rule.target),
    });
    let all = all
        .vpns
        .iter()
        .any(|one| one.carries_all && Some(one.name.as_str()) == vpn);
    let because = because.unwrap_or_else(|| {
        if all {
            "it carries all traffic"
        } else {
            "no rule mentions it"
        }
        .to_owned()
    });
    match path {
        Path::Vpn => format!("It goes through {}: {because}.", vpn.unwrap_or("a VPN")),
        Path::Direct => format!("It goes out directly: {because}."),
        Path::Tailscale => format!("It goes through Tailscale: {because}."),
        Path::Other => format!("It leaves through another interface: {because}."),
        Path::Unreachable => "It has no address or no route right now.".to_owned(),
    }
}
