//! One VPN as the engine sees it.

use std::net::{IpAddr, SocketAddr};

use ipnet::IpNet;
use splitway_core::{Traffic, VpnConfig};
use splitway_dns::Upstream;
use splitway_nm::{ConnectionId, Tunnel, VpnState};
use tokio::time::Instant;

use super::{VpnHealth, health::Health, reconnect::Backoff};

const DNS_PORT: u16 = 53;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outage {
    None,
    /// Down, and the user will be told at this time.
    Pending(Instant),
    Announced,
}

#[allow(clippy::struct_excessive_bools)] // Independent facts, not the phases of one state.
pub(super) struct Vpn {
    pub(super) name: String,
    pub(super) config: VpnConfig,
    pub(super) state: VpnState,
    pub(super) health: Health,
    pub(super) next_probe: Instant,
    /// The user wants it connected.
    pub(super) wanted: bool,
    /// Connect as soon as possible, once, even if reconnection is off.
    pub(super) connect_once: bool,
    pub(super) backoff: Backoff,
    pub(super) retry_at: Option<Instant>,
    pub(super) auth_failed: bool,
    /// We asked for the disconnection that is about to be reported.
    pub(super) stopping: bool,
    /// Asked to go down by us, and not down yet.
    pub(super) leaving: bool,
    /// It was healthy, so losing it is news.
    pub(super) carrying: bool,
    pub(super) outage: Outage,
    pub(super) next_repair: Instant,
    /// The routes of the server: what it has, except ours.
    pub(super) pushed: Vec<IpNet>,
    /// The kernel lost routes we had put in place, so all of them go in again.
    pub(super) put_back: bool,
    /// The connection it has now.
    pub(super) connection: Option<ConnectionId>,
    /// The last connection we began. Any other comes from someone else.
    pub(super) ours: Option<ConnectionId>,
    /// Someone else began the one that is on its way.
    pub(super) from_outside: bool,
    /// Its routes can be changed while it is up. Not over PPP.
    pub(super) routable: bool,
}

impl Vpn {
    pub(super) fn new(name: String, config: VpnConfig) -> Self {
        let now = Instant::now();
        Self {
            name,
            config,
            state: VpnState::Down,
            health: Health::default(),
            next_probe: now,
            wanted: false,
            connect_once: false,
            backoff: Backoff::default(),
            retry_at: None,
            auth_failed: false,
            stopping: false,
            leaving: false,
            carrying: false,
            outage: Outage::None,
            next_repair: now,
            pushed: Vec::new(),
            put_back: false,
            connection: None,
            ours: None,
            from_outside: false,
            routable: true,
        }
    }

    pub(super) fn tunnel(&self) -> Option<&Tunnel> {
        match &self.state {
            VpnState::Up(tunnel) => Some(tunnel),
            _ => None,
        }
    }

    pub(super) fn is_healthy(&self) -> bool {
        self.config.managed && self.tunnel().is_some() && self.health.is_responsive()
    }

    pub(super) fn view(&self) -> VpnHealth {
        match &self.state {
            VpnState::Down if self.auth_failed => VpnHealth::AuthFailed,
            // About to be connected: saying "off" meanwhile would look like a refusal.
            VpnState::Down if self.connect_once => VpnHealth::Connecting,
            VpnState::Down => VpnHealth::Off,
            _ if self.leaving => VpnHealth::Disconnecting,
            // NetworkManager never says it is up in a way we can use.
            _ if !self.routable => VpnHealth::Unsupported,
            VpnState::Connecting => VpnHealth::Connecting,
            VpnState::NeedsAuth => VpnHealth::NeedsAuth,
            VpnState::Up(_) if self.health.is_responsive() => VpnHealth::Healthy,
            VpnState::Up(_) => VpnHealth::Unresponsive,
        }
    }

    /// It should carry everything, and it can.
    pub(super) fn takes_all(&self) -> bool {
        self.is_healthy() && self.config.traffic == Traffic::All
    }

    /// The user does not want it any more, so nothing about it is news.
    pub(super) fn give_up(&mut self) {
        self.wanted = false;
        self.connect_once = false;
        self.retry_at = None;
        self.carrying = false;
        self.outage = Outage::None;
    }

    /// Brings it up again with new settings, without telling the user it went down.
    pub(super) fn expect_restart(&mut self) {
        self.stopping = true;
        self.leaving = true;
        self.wanted = true;
        self.connect_once = true;
        self.carrying = false;
        self.outage = Outage::None;
    }

    pub(super) fn upstream(&self) -> Option<Upstream> {
        let tunnel = self.tunnel()?;
        upstream(&tunnel.interface, &tunnel.dns)
    }
}

pub(super) fn upstream(interface: &str, servers: &[IpAddr]) -> Option<Upstream> {
    let servers: Vec<_> = servers
        .iter()
        .map(|ip| SocketAddr::new(*ip, DNS_PORT))
        .collect();
    (!servers.is_empty()).then(|| Upstream {
        servers,
        interface: interface.to_owned(),
    })
}
