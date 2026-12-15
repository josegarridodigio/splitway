//! Undoing what Splitway did to the system, for when it is not running.

use std::collections::BTreeSet;

use splitway_core::Config;
use splitway_nm::{Network, NmError, VpnState};
use tracing::warn;

use super::{Paths, state::State};

/// What could not be undone.
#[derive(Debug, thiserror::Error)]
pub enum CleanupError {
    #[error(transparent)]
    Network(#[from] NmError),
    #[error("the files of Splitway could not be read or written: {0}")]
    Files(String),
}

/// Removes the DNS device, so that names resolve as if Splitway did not exist.
///
/// # Errors
/// NetworkManager refused.
pub async fn remove_dns(network: &dyn Network) -> Result<(), CleanupError> {
    Ok(network.remove_dns_tun().await?)
}

/// Gives every VPN its original settings back and stops managing it. Returns
/// how many are connected, and so keep their split settings until they reconnect.
///
/// Doing it twice does nothing more.
///
/// # Errors
/// Something could not be undone. What was undone stays so, and the rest is
/// still remembered for another try.
pub async fn cleanup(network: &dyn Network, paths: &Paths) -> Result<usize, CleanupError> {
    let files = |error: &dyn std::fmt::Display| CleanupError::Files(error.to_string());
    remove_dns(network).await?;
    let mut state = State::load(&paths.state).map_err(|e| files(&e))?;
    // Giving the profiles back matters more than a file only the user can fix.
    let mut config = Config::load(&paths.config)
        .inspect_err(|error| warn!(%error, "the configuration is left as it is"))
        .ok();
    let mut connected = 0;
    for (vpn, saved) in state.saved.clone() {
        let tunnel = match network.state(&vpn).await {
            Ok(VpnState::Up(tunnel)) => Some(tunnel),
            Ok(_) | Err(NmError::UnknownVpn) => None,
            Err(error) => return Err(error.into()),
        };
        match network.restore(&vpn, &saved).await {
            // The user deleted the profile: there is nothing to give back.
            Ok(()) | Err(NmError::UnknownVpn) => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(tunnel) = tunnel {
            connected += 1;
            if let Some(applied) = state.applied.get(&vpn)
                && applied.device == tunnel.device
            {
                network
                    .apply_routes(&tunnel, &BTreeSet::new(), &applied.routes)
                    .await?;
            }
        }
        state.applied.remove(&vpn);
        state.saved.remove(&vpn);
        if let Some(config) = &mut config {
            if let Some(settings) = config.vpns.get_mut(&vpn) {
                settings.managed = false;
            }
            config.save(&paths.config).map_err(|e| files(&e))?;
        }
        state.save(&paths.state).map_err(|e| files(&e))?;
    }
    Ok(connected)
}
