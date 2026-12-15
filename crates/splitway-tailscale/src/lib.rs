//! Tailscale state and control for Splitway.
//!
//! Splitway lives beside Tailscale: it never changes its routes, its DNS or
//! its preferences. It only reads them, to explain what Tailscale takes first.

mod cli;

use async_trait::async_trait;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use splitway_core::DomainName;

pub use cli::TailscaleCli;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TsProfileId(pub String);

/// An account Tailscale is logged in to. One at most is active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TsProfile {
    pub id: TsProfileId,
    /// Different for each profile.
    pub label: String,
    /// The label without what had to be added, if another profile shares it.
    pub shared_label: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TsState {
    Stopped,
    /// Being turned off. Only whoever asked for it knows.
    Stopping,
    /// Only Tailscale itself can take the user through this.
    NeedsLogin,
    Starting,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TsStatus {
    pub state: TsState,
    /// The domain of the active profile's network.
    pub tailnet: Option<String>,
    pub profiles: Vec<TsProfile>,
    /// Whether this user may turn it on and off without a password.
    pub can_control: bool,
    /// Whether the list of profiles could be read, so that switching is safe.
    pub can_switch: bool,
    /// The device all traffic goes through.
    pub exit_node: Option<String>,
    pub routes: Vec<IpNet>,
    pub dns_suffixes: Vec<DomainName>,
}

impl TsStatus {
    pub fn active(&self) -> Option<&TsProfile> {
        self.profiles.iter().find(|profile| profile.active)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TsError {
    #[error("Tailscale is not installed")]
    NotInstalled,
    #[error("Tailscale did not answer in time")]
    Timeout,
    #[error("Tailscale: {0}")]
    Failed(String),
    #[error("Tailscale replaced that profile with another one")]
    Replaced,
    #[error("Tailscale answered in an unknown format")]
    Format,
}

#[async_trait]
pub trait Tailscale: Send + Sync {
    async fn status(&self) -> Result<TsStatus, TsError>;
    async fn set_up(&self, on: bool) -> Result<(), TsError>;
    async fn switch(&self, id: &TsProfileId) -> Result<(), TsError>;
}
