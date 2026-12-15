//! Addresses learned from DNS answers, and when to forget them.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    net::IpAddr,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::RuleId;

/// An address outlives its TTL by far: routes must not move under a session.
const MIN_LIFETIME: Duration = Duration::from_hours(24);
const STEP: Duration = Duration::from_hours(1);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Learned {
    by_rule: BTreeMap<RuleId, Vec<Entry>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    ip: IpAddr,
    expires: SystemTime,
}

impl Learned {
    /// Records that a name of `rule` resolved to `ip`.
    pub fn observe(&mut self, rule: RuleId, ip: IpAddr, ttl: Duration, now: SystemTime) {
        let expires = now + ttl.max(MIN_LIFETIME);
        let entries = self.by_rule.entry(rule).or_default();
        match entries.iter_mut().find(|e| e.ip == ip) {
            // Not at every question: each change is written to disk.
            Some(entry) if expires > entry.expires + STEP => entry.expires = expires,
            Some(_) => {}
            None => entries.push(Entry { ip, expires }),
        }
    }

    /// Forgets what is past its lifetime, except addresses in use.
    pub fn expire(&mut self, now: SystemTime, in_use: &HashSet<IpAddr>) {
        for entries in self.by_rule.values_mut() {
            entries.retain(|e| e.expires > now || in_use.contains(&e.ip));
        }
        self.by_rule.retain(|_, entries| !entries.is_empty());
    }

    /// The addresses of a rule, oldest first.
    pub fn addresses(&self, rule: RuleId) -> impl Iterator<Item = IpAddr> {
        self.by_rule.get(&rule).into_iter().flatten().map(|e| e.ip)
    }

    /// Forgets the addresses of every other rule.
    pub fn retain_rules(&mut self, rules: &BTreeSet<RuleId>) {
        self.by_rule.retain(|rule, _| rules.contains(rule));
    }

    pub fn forget(&mut self, rule: RuleId) {
        self.by_rule.remove(&rule);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_hours(1);
    const MINUTE: Duration = Duration::from_mins(1);
    const RULE: RuleId = RuleId(1);

    fn ip(last: u8) -> IpAddr {
        [192, 0, 2, last].into()
    }

    fn kept(ttl: Duration, after: Duration, in_use: bool) -> bool {
        let start = SystemTime::UNIX_EPOCH;
        let mut learned = Learned::default();
        learned.observe(RULE, ip(1), ttl, start);
        let used = in_use.then(|| ip(1)).into_iter().collect();
        learned.expire(start + after, &used);
        learned.addresses(RULE).count() == 1
    }

    #[test]
    fn address_lives_24h_or_ttl() {
        assert!(kept(MINUTE, 23 * HOUR + 59 * MINUTE, false));
        assert!(!kept(MINUTE, 24 * HOUR + MINUTE, false));
        assert!(kept(48 * HOUR, 47 * HOUR, false));
        assert!(kept(MINUTE, 72 * HOUR, true));
    }

    #[test]
    fn seeing_an_address_again_extends_it_in_place() {
        let start = SystemTime::UNIX_EPOCH;
        let mut learned = Learned::default();
        learned.observe(RULE, ip(9), MINUTE, start);
        learned.observe(RULE, ip(1), MINUTE, start);
        learned.observe(RULE, ip(9), MINUTE, start + 20 * HOUR);
        assert_eq!(learned.addresses(RULE).collect::<Vec<_>>(), [ip(9), ip(1)]);
        learned.expire(start + 30 * HOUR, &HashSet::new());
        assert_eq!(learned.addresses(RULE).collect::<Vec<_>>(), [ip(9)]);
        learned.forget(RULE);
        assert_eq!(learned, Learned::default());
    }

    #[test]
    fn asking_again_soon_changes_nothing() {
        let start = SystemTime::UNIX_EPOCH;
        let mut learned = Learned::default();
        learned.observe(RULE, ip(1), MINUTE, start);
        let before = learned.clone();
        learned.observe(RULE, ip(1), MINUTE, start + 30 * MINUTE);
        assert_eq!(learned, before);
        learned.observe(RULE, ip(1), MINUTE, start + 2 * HOUR);
        assert_ne!(learned, before);
    }
}
