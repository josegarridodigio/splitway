//! What a rule points at: an address range, a domain or a wildcard.

use std::{fmt, net::IpAddr, str::FromStr};

use ipnet::IpNet;
use serde::Serialize;

use crate::RuleError;

/// A lowercase ASCII (punycode) domain name without a trailing dot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct DomainName(String);

impl DomainName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The destination of a rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Net(IpNet),
    Domain(DomainName),
    Wildcard(DomainName),
}

fn invalid(reason: impl Into<String>) -> RuleError {
    RuleError::Invalid(reason.into())
}

impl FromStr for DomainName {
    type Err = RuleError;

    fn from_str(input: &str) -> Result<Self, RuleError> {
        let name = input.strip_suffix('.').unwrap_or(input);
        let ascii = idna::domain_to_ascii(name).map_err(|_| invalid("not a valid domain name"))?;
        let labels: Vec<&str> = ascii.split('.').collect();
        if labels.len() < 2 {
            return Err(invalid("a domain needs at least two parts"));
        }
        if ascii.len() > 253 || !labels.iter().all(|label| is_label(label)) {
            return Err(invalid("not a valid domain name"));
        }
        // A numeric last label is a mistyped address, never a domain.
        if labels
            .last()
            .is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid("not a valid IP address"));
        }
        Ok(Self(ascii))
    }
}

fn is_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

impl FromStr for Target {
    type Err = RuleError;

    /// Accepts what people paste: an address, a range, a domain, a wildcard or
    /// a whole URL, of which only the host is kept.
    fn from_str(input: &str) -> Result<Self, RuleError> {
        let input = input.trim();
        let (is_url, rest) = match input.split_once("://") {
            // Further on it belongs to the path or the query.
            Some((scheme, rest)) if !scheme.contains(['/', '?', '#']) => (true, rest),
            _ => (false, input),
        };
        if !is_url {
            if let Ok(net) = rest.parse::<IpNet>() {
                return Ok(Self::Net(net.trunc()));
            }
            if let Ok(ip) = rest.parse::<IpAddr>() {
                return Ok(Self::Net(ip.into()));
            }
            if let Some((ip, prefix)) = rest.split_once('/')
                && ip.parse::<IpAddr>().is_ok()
                && !prefix.is_empty()
                && prefix.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(invalid("the prefix length is out of range"));
            }
        }
        let host = host_of(rest);
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(Self::Net(ip.into()));
        }
        match host.strip_prefix("*.") {
            Some(base) => base.parse().map(Self::Wildcard),
            None => host.parse().map(Self::Domain),
        }
    }
}

/// The host of `user@host:port/path?query#fragment`.
fn host_of(rest: &str) -> &str {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if let Some((ip, _)) = host.strip_prefix('[').and_then(|h| h.split_once(']')) {
        return ip;
    }
    match host.split_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

impl fmt::Display for DomainName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(net) => net.fmt(f),
            Self::Domain(name) => name.fmt(f),
            Self::Wildcard(name) => write!(f, "*.{name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn canonical(input: &str) -> String {
        input
            .parse::<Target>()
            .map_or_else(|e| format!("error: {e}"), |t| t.to_string())
    }

    #[test]
    fn parses_pasted_input() {
        for (input, expected) in [
            (" HTTPS://Build.Example.com:8443/x ", "build.example.com"),
            ("https://user@build.example.com?q=1", "build.example.com"),
            ("build.example.com.", "build.example.com"),
            ("build.example.com/path", "build.example.com"),
            (
                "build.example.com/login?next=https://other.example/x",
                "build.example.com",
            ),
            (
                "build.example.com?u=http://other.example",
                "build.example.com",
            ),
            ("*.Example.com", "*.example.com"),
            ("203.0.113.7", "203.0.113.7/32"),
            ("203.0.113.7:8080", "203.0.113.7/32"),
            ("http://203.0.113.7/24", "203.0.113.7/32"),
            ("203.0.113.7/24", "203.0.113.0/24"),
            ("2001:db8::1", "2001:db8::1/128"),
            ("https://[2001:db8::1]:8443/", "2001:db8::1/128"),
            ("bücher.example", "xn--bcher-kva.example"),
        ] {
            assert_eq!(canonical(input), expected, "input {input:?}");
        }
    }

    #[test]
    fn rejects_bad_targets() {
        let long_label = format!("{}.example.com", "a".repeat(64));
        for input in [
            "",
            "*",
            "*.",
            "*.com",
            "a.*.example.com",
            "exa mple.com",
            "localhost",
            "203.0.113.7/99",
            "300.1.1.1",
            "-a.example.com",
            "a..example.com",
            &long_label,
        ] {
            assert!(
                matches!(input.parse::<Target>(), Err(RuleError::Invalid(_))),
                "input {input:?} gave {}",
                canonical(input)
            );
        }
    }

    proptest! {
        #[test]
        fn display_round_trips(host in "[a-z][a-z0-9]{0,9}(\\.[a-z][a-z0-9]{0,9}){1,3}", wild: bool, ip: u32, len in 0u8..=32) {
            let net = ipnet::Ipv4Net::new(ip.into(), len).unwrap().trunc();
            let name = if wild { format!("*.{host}") } else { host };
            // A two-label minimum applies below the wildcard, so every generated name is valid.
            for text in [name, net.to_string()] {
                let target: Target = text.parse().unwrap();
                prop_assert_eq!(target.to_string(), text);
            }
        }

        #[test]
        fn parsing_never_panics(input in ".*") {
            let _ = input.parse::<Target>();
        }
    }
}
