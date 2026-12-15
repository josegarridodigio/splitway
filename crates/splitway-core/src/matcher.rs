//! Which rule a name belongs to.

use std::collections::BTreeSet;

use crate::{DomainName, Rule, RuleSet, Target};

/// The enabled rule for `name`: an exact domain first, then the longest wildcard.
pub fn match_name<'a>(rules: &'a RuleSet, name: &DomainName) -> Option<&'a Rule> {
    let specificity = |rule: &Rule| match &rule.target {
        Target::Domain(domain) if domain == name => Some(usize::MAX),
        Target::Wildcard(base) if is_subdomain(name, base) => Some(base.as_str().len()),
        _ => None,
    };
    rules
        .iter()
        .filter(|rule| rule.enabled)
        .filter_map(|rule| Some((specificity(rule)?, rule)))
        .max_by_key(|(specificity, _)| *specificity)
        .map(|(_, rule)| rule)
}

fn is_subdomain(name: &DomainName, base: &DomainName) -> bool {
    name.as_str()
        .strip_suffix(base.as_str())
        .is_some_and(|rest| rest.ends_with('.'))
}

/// The domains whose queries must reach the DNS responder.
pub fn routing_domains(rules: &RuleSet) -> BTreeSet<DomainName> {
    rules
        .iter()
        .filter(|rule| rule.enabled)
        .filter_map(|rule| match &rule.target {
            Target::Domain(name) | Target::Wildcard(name) => Some(name.clone()),
            Target::Net(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalNet, VpnId};

    fn rules(targets: &[&str]) -> RuleSet {
        let mut set = RuleSet::default();
        for target in targets {
            set.add(
                target.parse().unwrap(),
                VpnId("office".into()),
                &LocalNet::default(),
            )
            .unwrap();
        }
        set
    }

    fn matched(set: &RuleSet, name: &str) -> Option<String> {
        match_name(set, &name.parse().unwrap()).map(|r| r.target.to_string())
    }

    #[test]
    fn exact_beats_wildcard_and_longer_wildcard_wins() {
        let set = rules(&["*.example.com", "*.dev.example.com", "a.dev.example.com"]);
        assert_eq!(
            matched(&set, "a.dev.example.com").as_deref(),
            Some("a.dev.example.com")
        );
        assert_eq!(
            matched(&set, "b.dev.example.com").as_deref(),
            Some("*.dev.example.com")
        );
        assert_eq!(
            matched(&set, "www.example.com").as_deref(),
            Some("*.example.com")
        );
    }

    #[test]
    fn wildcard_matches_any_depth_not_apex() {
        let set = rules(&["*.example.com"]);
        assert!(matched(&set, "a.b.c.example.com").is_some());
        assert_eq!(matched(&set, "example.com"), None);
        assert_eq!(matched(&set, "notexample.com"), None);
        assert_eq!(matched(&rules(&["example.com"]), "www.example.com"), None);
    }

    #[test]
    fn disabled_rules_never_match() {
        let mut set = rules(&["*.example.com", "a.example.com"]);
        let exact = set.iter().nth(1).unwrap().id;
        set.set_enabled(exact, false);
        assert_eq!(
            matched(&set, "a.example.com").as_deref(),
            Some("*.example.com")
        );
        assert_eq!(routing_domains(&set).len(), 1);
    }

    #[test]
    fn routing_domains_cover_exact_and_wildcard() {
        let set = rules(&[
            "example.com",
            "*.example.com",
            "203.0.113.7",
            "a.example.net",
        ]);
        let domains: Vec<String> = routing_domains(&set)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(domains, ["a.example.net", "example.com"]);
    }
}
