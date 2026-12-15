//! Lets an AI agent manage Splitway, over the Model Context Protocol.
//!
//! A thin client of the daemon: it holds no state and opens no port. It offers
//! what the command line does, with the same checks and the same answers.

mod tools;

use std::fmt;

use futures_util::future::BoxFuture;
use rmcp::{ServiceExt, transport::stdio};
use splitway_api::DoctorReport;

/// How the server examines the installation, which is the program's business.
pub type Examine = fn() -> BoxFuture<'static, DoctorReport>;

/// The session with the agent could not start or ended badly.
#[derive(Debug)]
pub struct ServeError(String);

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the MCP session failed: {}", self.0)
    }
}

impl std::error::Error for ServeError {}

/// Serves one agent on standard input and output until it leaves.
///
/// # Errors
/// The session could not start or ended badly.
pub async fn serve(examine: Examine) -> Result<(), ServeError> {
    let session = tools::Server::new(examine).serve(stdio()).await;
    let session = session.map_err(|error| ServeError(error.to_string()))?;
    session
        .waiting()
        .await
        .map(drop)
        .map_err(|error| ServeError(error.to_string()))
}
