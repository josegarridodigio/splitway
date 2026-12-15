//! What the DNS responder needs to know, shared with the engine.

use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use async_trait::async_trait;
use splitway_core::{DomainName, RuleId, RuleSet, TsProfileId, VpnId, is_within, match_name};
use splitway_dns::{Policy, Route, Upstream};
use tokio::sync::{mpsc, oneshot};

use super::{Input, TAILSCALE_INTERFACE};

/// The state of routing that answers depend on.
#[derive(Debug, Default)]
pub(super) struct Routing {
    pub(super) rules: RuleSet,
    /// The VPN that carries all traffic now.
    pub(super) all: Option<VpnId>,
    /// Every managed VPN, with its servers while it is healthy.
    pub(super) vpns: BTreeMap<VpnId, VpnDns>,
    pub(super) physical: Option<Upstream>,
    /// The Tailscale profile in use.
    pub(super) tailscale: Option<TsDns>,
}

/// What Tailscale resolves by itself.
#[derive(Debug)]
pub(super) struct TsDns {
    pub(super) profile: TsProfileId,
    pub(super) suffixes: Vec<DomainName>,
}

impl TsDns {
    /// Its server, for the names only it knows.
    fn upstream(&self, name: &DomainName) -> Option<Upstream> {
        let known = self
            .suffixes
            .iter()
            .any(|own| is_within(name, own.as_str()));
        known.then(|| Upstream {
            servers: vec![([100, 100, 100, 100], 53).into()],
            interface: TAILSCALE_INTERFACE.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct VpnDns {
    pub(super) upstream: Option<Upstream>,
    pub(super) has_ipv6: bool,
}

/// The daemon's side of the DNS responder.
#[derive(Debug, Clone)]
pub struct DaemonPolicy {
    routing: Arc<RwLock<Routing>>,
    input: mpsc::WeakSender<Input>,
}

impl DaemonPolicy {
    pub(super) fn new(input: &mpsc::Sender<Input>) -> Self {
        // Weak, so that the responder does not keep a stopped daemon alive.
        Self {
            routing: Arc::default(),
            input: input.downgrade(),
        }
    }

    pub(super) fn set(&self, routing: Routing) {
        *self.routing.write().unwrap_or_else(PoisonError::into_inner) = routing;
    }

    /// The rule for a name, whatever the state of its VPN.
    pub(super) fn rule_for(&self, name: &DomainName) -> Option<RuleId> {
        self.read(|routing| match_name(&routing.rules, name).map(|rule| rule.id))
    }

    fn read<T>(&self, f: impl FnOnce(&Routing) -> T) -> T {
        f(&self.routing.read().unwrap_or_else(PoisonError::into_inner))
    }
}

#[async_trait]
impl Policy for DaemonPolicy {
    fn classify(&self, name: &DomainName) -> Route {
        self.read(|routing| {
            let rule = match_name(&routing.rules, name);
            if let Some((rule, profile)) = rule.and_then(|r| Some((r.id, r.via.tailscale()?))) {
                let dns = routing
                    .tailscale
                    .as_ref()
                    .filter(|dns| dns.profile == *profile);
                let upstream = dns.and_then(|dns| dns.upstream(name));
                return Route::Tailscale { rule, upstream };
            }
            let found = rule.and_then(|r| Some((r.id, routing.vpns.get(r.via.vpn()?)?)));
            if let Some((rule, dns)) = found {
                let (upstream, has_ipv6) = (dns.upstream.clone(), dns.has_ipv6);
                return Route::Vpn {
                    rule,
                    upstream,
                    has_ipv6,
                };
            }
            let all = routing.all.as_ref().and_then(|vpn| routing.vpns.get(vpn));
            all.map_or(Route::Plain, |dns| Route::All {
                upstream: dns.upstream.clone(),
                has_ipv6: dns.has_ipv6,
            })
        })
    }

    fn physical(&self) -> Option<Upstream> {
        self.read(|routing| routing.physical.clone())
    }

    async fn wanted(&self, rule: RuleId) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        let (done, ready) = oneshot::channel();
        if input.send(Input::Wanted(rule, done)).await.is_ok() {
            let _ = ready.await;
        }
    }

    async fn learned(&self, rule: RuleId, addresses: &[(IpAddr, Duration)]) {
        let Some(input) = self.input.upgrade() else {
            return;
        };
        let (done, routed) = oneshot::channel();
        if input
            .send(Input::Learned(rule, addresses.to_vec(), done))
            .await
            .is_ok()
        {
            let _ = routed.await;
        }
    }
}
