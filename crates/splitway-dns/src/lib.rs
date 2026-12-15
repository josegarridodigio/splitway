//! DNS responder for the domains Splitway routes.
//!
//! systemd-resolved sends the listed domains to the address of a tun device
//! owned by the user. This crate reads the raw packets, resolves the names
//! upstream and makes sure the route exists before the answer is sent.

mod forward;
mod message;
mod responder;
mod stack;

pub use forward::{Upstream, probe};
pub use responder::{Policy, Responder, Route, Transport};
pub use stack::{PacketIo, open_tun, serve};
