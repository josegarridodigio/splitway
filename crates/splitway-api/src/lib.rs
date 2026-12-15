//! What programs need to talk to the Splitway daemon.
//!
//! The command line, the MCP server and the daemon share these types, so the
//! three always agree.

mod client;
mod error;
mod privacy;
mod types;

pub use client::{Call, Client, Options};
pub use error::{ApiError, ErrorCode};
pub use types::{
    API, Activity, Cause, Change, Check, ConfigDocument, DoctorCheck, DoctorReport, Failure,
    History, Origin, Path, Permissions, Probe, Rule, RuleDocument, RuleState, Status, Tailscale,
    TailscaleProfile, TailscaleState, Traffic, Vpn, VpnDocument, VpnHealth, schemas,
};

pub const BUS_NAME: &str = "io.github.josegarridodigio.Splitway1";
pub const OBJECT: &str = "/io/github/josegarridodigio/Splitway1";
pub const INTERFACE: &str = BUS_NAME;
