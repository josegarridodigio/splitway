//! What the daemon remembers between runs, apart from the configuration.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use splitway_api::Activity;
use splitway_core::{Learned, VpnId};
use splitway_nm::SavedProfile;
use splitway_tailscale::TsProfileId;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct State {
    #[serde(default)]
    pub(super) learned: Learned,
    /// How each managed profile was before Splitway changed it.
    #[serde(default)]
    pub(super) saved: BTreeMap<VpnId, SavedProfile>,
    /// The routes left on each live device, so that a new run can remove them.
    #[serde(default)]
    pub(super) applied: BTreeMap<VpnId, Applied>,
    /// The latest changes, the newest first.
    #[serde(default)]
    pub(super) history: Vec<Activity>,
    /// The network of each Tailscale profile seen in use. Two of them can
    /// have the same name and account, and then only this tells them apart.
    #[serde(default)]
    pub(super) tailnets: BTreeMap<TsProfileId, String>,
    #[serde(default)]
    pub(super) paused: Paused,
}

/// The VPNs the user turned off in one login session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Paused {
    pub(super) session: String,
    pub(super) vpns: BTreeSet<VpnId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Applied {
    pub(super) device: String,
    pub(super) routes: BTreeSet<IpNet>,
}

impl State {
    pub(super) fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn save(&self, path: &Path) -> io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec(self)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}
