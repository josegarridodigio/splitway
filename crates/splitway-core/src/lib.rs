//! Rules, name matching and route planning for Splitway.
//!
//! This crate is pure: it never touches the network. The daemon feeds it what
//! it observes and applies what it computes.

mod rule;
mod target;

pub use rule::{LocalNet, Rule, RuleError, RuleId, RuleSet, VpnId, Warning};
pub use target::{DomainName, Target};
