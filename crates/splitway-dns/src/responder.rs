//! What to answer to each query.

use std::{net::IpAddr, time::Duration};

use async_trait::async_trait;
use hickory_proto::{
    op::{Message, ResponseCode},
    rr::RecordType,
};
use splitway_core::{DomainName, RuleId};
use tokio::time::{Instant, timeout_at};
use tracing::warn;

use crate::{
    Upstream,
    forward::forward,
    message::{Query, address_query, addresses},
};

/// How long an answer waits for its route.
const ROUTING_TIMEOUT: Duration = Duration::from_millis(500);
/// The same while Tailscale is being turned on. The system asks again after 5 s.
const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(3);

/// Where a name is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The name belongs to a rule. Without `upstream` its VPN is down.
    Vpn {
        rule: RuleId,
        upstream: Option<Upstream>,
        has_ipv6: bool,
    },
    /// The name belongs to a rule of a Tailscale account. With `upstream`,
    /// only Tailscale knows it.
    Tailscale {
        rule: RuleId,
        upstream: Option<Upstream>,
    },
    /// The name belongs to no rule, but a VPN carries all traffic.
    All {
        upstream: Option<Upstream>,
        has_ipv6: bool,
    },
    /// The name belongs to no rule.
    Plain,
}

/// The decisions the responder leaves to the daemon.
#[async_trait]
pub trait Policy: Send + Sync + 'static {
    fn classify(&self, name: &DomainName) -> Route;

    /// The servers of the physical connection, if there is one.
    fn physical(&self) -> Option<Upstream>;

    /// A program asked for a name of a Tailscale rule. Returns once that
    /// account is in use, or at once if it is not going to be.
    async fn wanted(&self, rule: RuleId);

    /// Takes the addresses a rule resolved to. Returns once they are routed.
    async fn learned(&self, rule: RuleId, addresses: &[(IpAddr, Duration)]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
}

#[derive(Debug)]
pub struct Responder<P> {
    policy: P,
}

impl<P: Policy> Responder<P> {
    pub fn new(policy: P) -> Self {
        Self { policy }
    }

    /// The IPv4 addresses of a name, resolved and routed like any other query.
    pub async fn lookup(&self, name: &DomainName) -> Vec<IpAddr> {
        let Some(bytes) = address_query(name) else {
            return Vec::new();
        };
        let Some(query) = Query::parse(&bytes) else {
            return Vec::new();
        };
        // Splitway's own curiosity is no reason to turn Tailscale on.
        let Some(reply) = self
            .resolve(&query, &bytes, Instant::now() + ROUTING_TIMEOUT)
            .await
        else {
            return Vec::new();
        };
        let Ok(reply) = Message::from_vec(&reply) else {
            return Vec::new();
        };
        addresses(&reply).into_iter().map(|(ip, _)| ip).collect()
    }

    /// Answers one query. `None` means it deserves no answer.
    pub async fn answer(&self, bytes: &[u8], via: Transport) -> Option<Vec<u8>> {
        let query = Query::parse(bytes)?;
        let limit = Instant::now() + TAILSCALE_TIMEOUT;
        if let Route::Tailscale { rule, .. } = self.route(&query) {
            let _ = timeout_at(limit, self.policy.wanted(rule)).await;
        }
        let reply = self.resolve(&query, bytes, limit).await?;
        match via {
            Transport::Udp => query.fit_udp(reply),
            Transport::Tcp => Some(reply),
        }
    }

    fn route(&self, query: &Query) -> Route {
        let name = query.name();
        name.map_or(Route::Plain, |name| self.policy.classify(&name))
    }

    /// `limit` is how long the answer may wait for Tailscale.
    async fn resolve(&self, query: &Query, bytes: &[u8], limit: Instant) -> Option<Vec<u8>> {
        let route = self.route(query);
        let by_tailscale = matches!(route, Route::Tailscale { .. });
        let physical = self.policy.physical();
        let (rule, has_ipv6, upstreams) = match route {
            Route::Plain => (None, true, [None, physical]),
            Route::All { upstream, has_ipv6 } => (None, has_ipv6, [upstream, physical]),
            Route::Tailscale { rule, upstream } => (Some(rule), true, [upstream, physical]),
            Route::Vpn {
                rule,
                upstream,
                has_ipv6,
            } => (Some(rule), has_ipv6, [upstream, physical]),
        };
        // These answers would lead around the route: IPv6 addresses the VPN
        // cannot carry, and address hints nobody would learn.
        let bypasses = match query.kind() {
            RecordType::AAAA => !has_ipv6,
            // For a rule, the hints in these would never be learned.
            RecordType::HTTPS | RecordType::SVCB => !has_ipv6 || rule.is_some(),
            _ => false,
        };
        if bypasses {
            return query.empty_reply(ResponseCode::NoError);
        }
        let Some(reply) = forward(query, bytes, upstreams.into_iter().flatten()).await else {
            return query.empty_reply(ResponseCode::ServFail);
        };
        if let Some(rule) = rule {
            let mut found = addresses(&reply.message);
            found.retain(|(ip, _)| ip.is_ipv4() || has_ipv6);
            let soon = Instant::now() + ROUTING_TIMEOUT;
            let routed_by = if by_tailscale { limit.max(soon) } else { soon };
            // Late routing is better than no answer: the daemon shows the rule as pending.
            if !found.is_empty()
                && timeout_at(routed_by, self.policy.learned(rule, &found))
                    .await
                    .is_err()
            {
                warn!("a route was not ready in time");
            }
        }
        Some(reply.bytes)
    }
}
