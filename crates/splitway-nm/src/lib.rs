//! NetworkManager client for Splitway.
//!
//! Everything here works with the permissions of a normal desktop user.
//! Secrets are never requested: the desktop's own agent provides them.

mod bus;
mod client;
mod events;
mod profile;
mod reapply;
mod tun;

use std::{collections::BTreeSet, net::IpAddr};

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use splitway_core::{DomainName, LocalNet, VpnId};

pub use client::NetworkManager;
pub use tun::{DNS_TUN, RESPONDER_ADDRESS};

/// A VPN the user has configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnProfile {
    pub id: VpnId,
    pub name: String,
    /// Whether its routes can be changed while it is up. A VPN that runs over
    /// PPP has a device that NetworkManager never activates, and
    /// `Device.Reapply` refuses it.
    pub routable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VpnState {
    Down,
    Connecting,
    /// The desktop is asking the user for credentials.
    NeedsAuth,
    /// Connected, but with no device whose routes can be changed: it is about
    /// to appear, or never will because the VPN runs over PPP.
    Activated,
    Up(Tunnel),
}

/// A connected VPN, as far as routing is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunnel {
    /// D-Bus path of the device.
    pub device: String,
    pub interface: String,
    pub dns: Vec<IpAddr>,
    pub has_ipv6: bool,
    /// Every route it has now, without the default one. Those we added are
    /// among them: NetworkManager does not tell them from the server's.
    pub routes: Vec<IpNet>,
}

/// The connection that carries unlisted traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Physical {
    pub interface: String,
    pub dns: Vec<IpAddr>,
    pub local: LocalNet,
}

/// The values of a profile before Splitway managed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProfile {
    pub never_default4: bool,
    pub never_default6: bool,
}

impl SavedProfile {
    /// The VPN carries only the routes it is given.
    pub const SPLIT: Self = Self {
        never_default4: true,
        never_default6: true,
    };
    /// What NetworkManager does with a new VPN.
    pub const DEFAULT: Self = Self {
        never_default4: false,
        never_default6: false,
    };
}

/// One connection of a VPN. The next one has another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    /// Enough for the user's own VPNs.
    pub own: bool,
    /// Also for the VPNs shared by every user.
    pub shared: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    /// Wrong or missing credentials: trying again would not help.
    Credentials,
    Other(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NmEvent {
    VpnChanged(VpnId),
    VpnFailed(VpnId, FailReason),
    /// The connection ended. `by_user` covers every program acting for the user.
    VpnStopped {
        vpn: VpnId,
        /// Which connection ended. Another can have begun already.
        connection: ConnectionId,
        by_user: bool,
    },
    /// An address, route, DNS server or connection changed somewhere.
    NetworkChanged,
    /// NetworkManager started again and knows nothing about us.
    Restarted,
}

#[derive(Debug, thiserror::Error)]
pub enum NmError {
    #[error("NetworkManager is not running")]
    Unavailable,
    #[error("NetworkManager refused: {0}")]
    Denied(String),
    #[error("this VPN profile no longer exists")]
    UnknownVpn,
    #[error("the connection kept changing while it was being updated")]
    Contended,
    #[error("NetworkManager did not answer in time")]
    Timeout,
    #[error("D-Bus: {0}")]
    Bus(zbus::Error),
}

/// Which names the DNS tun answers for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsScope {
    /// These domains and their subdomains. With none, there is no device.
    Domains(BTreeSet<DomainName>),
    /// Every name that no other device claims.
    Everything,
}

/// What Splitway needs from the system's network configuration.
#[async_trait]
pub trait Network: Send + Sync {
    async fn profiles(&self) -> Result<Vec<VpnProfile>, NmError>;
    /// How a VPN is, and which of its connections that is about.
    async fn status(&self, vpn: &VpnId) -> Result<(VpnState, Option<ConnectionId>), NmError>;

    async fn state(&self, vpn: &VpnId) -> Result<VpnState, NmError> {
        Ok(self.status(vpn).await?.0)
    }

    async fn physical(&self) -> Result<Option<Physical>, NmError>;
    /// Begins a connection, and says which.
    async fn connect(&self, vpn: &VpnId) -> Result<ConnectionId, NmError>;
    async fn disconnect(&self, vpn: &VpnId) -> Result<(), NmError>;

    /// The settings its profile has now.
    async fn settings(&self, vpn: &VpnId) -> Result<SavedProfile, NmError>;

    /// Stops the VPN from carrying all traffic from its next connection on.
    async fn manage(&self, vpn: &VpnId) -> Result<SavedProfile, NmError>;

    /// Undoes [`Network::manage`].
    async fn restore(&self, vpn: &VpnId, saved: &SavedProfile) -> Result<(), NmError>;

    /// Changes the routes of a live tunnel, leaving every other route alone.
    async fn apply_routes(
        &self,
        tunnel: &Tunnel,
        add: &BTreeSet<IpNet>,
        remove: &BTreeSet<IpNet>,
    ) -> Result<(), NmError>;

    /// Sends these queries to the DNS tun, creating it if needed.
    async fn ensure_dns_tun(&self, scope: &DnsScope) -> Result<(), NmError>;
    async fn remove_dns_tun(&self) -> Result<(), NmError>;

    /// Whether the DNS tun is there. It can go away without us: the user may
    /// delete it, and its activation may fail later.
    async fn has_dns_tun(&self) -> Result<bool, NmError>;

    /// What NetworkManager lets this process do without a password.
    async fn permissions(&self) -> Result<Permissions, NmError>;

    /// Events from the moment this returns.
    async fn events(&self) -> Result<BoxStream<'static, NmEvent>, NmError>;
}
