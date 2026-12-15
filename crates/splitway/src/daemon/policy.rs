//! What the DNS responder needs to know, shared with the engine.

use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use async_trait::async_trait;
use splitway_core::{DomainName, RuleId, RuleSet, VpnId, match_name};
use splitway_dns::{Policy, Route, Upstream};
use tokio::sync::{mpsc, oneshot};

use super::Input;

/// The state of routing that answers depend on.
#[derive(Debug, Default)]
pub(super) struct Routing {
    pub(super) rules: RuleSet,
    /// Every managed VPN, with its servers while it is healthy.
    pub(super) vpns: BTreeMap<VpnId, VpnDns>,
    pub(super) physical: Option<Upstream>,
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
            let found = rule.and_then(|rule| Some((rule.id, routing.vpns.get(&rule.vpn)?)));
            found.map_or(Route::Plain, |(rule, dns)| Route::Vpn {
                rule,
                upstream: dns.upstream.clone(),
                has_ipv6: dns.has_ipv6,
            })
        })
    }

    fn physical(&self) -> Option<Upstream> {
        self.read(|routing| routing.physical.clone())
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
