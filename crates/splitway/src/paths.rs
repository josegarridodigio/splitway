//! Where Splitway keeps its files, following the XDG conventions.

use std::{env, io, path::PathBuf};

use crate::daemon::Paths;

/// The directory named by `variable`, or `fallback` under the home directory.
pub(crate) fn base(variable: &str, fallback: &str) -> io::Result<PathBuf> {
    let absolute = |path: PathBuf| path.is_absolute().then_some(path);
    if let Some(path) = env::var_os(variable).map(PathBuf::from).and_then(absolute) {
        return Ok(path);
    }
    let home = env::home_dir().and_then(absolute);
    home.map(|home| home.join(fallback))
        .ok_or_else(|| io::Error::other("no home directory"))
}

impl Paths {
    /// The user's own files.
    ///
    /// # Errors
    /// There is no home directory.
    pub fn of_user() -> io::Result<Self> {
        Ok(Self {
            config: base("XDG_CONFIG_HOME", ".config")?.join("splitway/config.toml"),
            state: base("XDG_STATE_HOME", ".local/state")?.join("splitway/state.json"),
        })
    }
}
