//! Rules, name matching and route planning for Splitway.
//!
//! This crate never touches the network. The daemon feeds it what it observes
//! and applies what it computes.

mod config;
mod learned;
mod matcher;
mod plan;
mod rule;
mod target;

pub use config::{Config, ConfigError, Traffic, VpnConfig};
pub use learned::Learned;
pub use matcher::{match_name, routing_domains};
pub use plan::{Issue, MAX_ROUTES_PER_VPN, RoutePlan, effective, plan};
pub use rule::{
    LocalNet, Rule, RuleError, RuleId, RuleSet, TailscaleNet, TsProfileId, Via, VpnId, Warning,
    is_within,
};
pub use target::{DomainName, Target};
