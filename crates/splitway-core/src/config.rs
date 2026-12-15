//! The user's configuration file.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};

use crate::{Rule, RuleError, RuleId, RuleSet, TsProfileId, Via, VpnId};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub rules: RuleSet,
    pub vpns: BTreeMap<VpnId, VpnConfig>,
    pub notifications: bool,
    /// Whether opening a destination turns Tailscale on, if it is off.
    pub tailscale_on_demand: bool,
}

/// How Splitway treats one VPN.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VpnConfig {
    pub managed: bool,
    pub connect_at_login: bool,
    pub reconnect: bool,
    #[serde(default)]
    pub traffic: Traffic,
}

/// What goes through a managed VPN.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Traffic {
    /// Only the destinations with a rule.
    #[default]
    Chosen,
    /// Everything. At most one VPN can be like this.
    All,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read the configuration: {0}")]
    Io(#[from] io::Error),
    #[error("the configuration is not valid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("the configuration has version {0}, which this release does not know")]
    Version(u32),
    #[error("rule {0:?}: {1}")]
    Rule(String, RuleError),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    version: u32,
    #[serde(default = "enabled")]
    notifications: bool,
    #[serde(default = "enabled")]
    tailscale_on_demand: bool,
    #[serde(default)]
    vpns: BTreeMap<VpnId, VpnConfig>,
    #[serde(default)]
    rules: Vec<RuleEntry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleEntry {
    id: RuleId,
    target: String,
    // One of the two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vpn: Option<VpnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tailscale: Option<TsProfileId>,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn enabled() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            rules: RuleSet::default(),
            vpns: BTreeMap::new(),
            notifications: true,
            tailscale_on_demand: true,
        }
    }
}

impl Config {
    /// Reads the file. A missing file is the default configuration.
    ///
    /// # Errors
    /// The file cannot be read or is not valid. It is never modified.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let file: ConfigFile = toml::from_str(&text)?;
        if file.version != VERSION {
            return Err(ConfigError::Version(file.version));
        }
        let mut rules = RuleSet::default();
        for raw in file.rules {
            let error = |e| ConfigError::Rule(raw.target.clone(), e);
            let target = raw.target.parse().map_err(error)?;
            let via = match (raw.vpn, raw.tailscale) {
                (Some(vpn), None) => Via::Vpn(vpn),
                (None, Some(profile)) => Via::Tailscale(profile),
                _ => {
                    let reason = "it needs either a VPN or a Tailscale profile";
                    return Err(error(RuleError::Invalid(reason.to_owned())));
                }
            };
            let rule = Rule {
                id: raw.id,
                target,
                via,
                enabled: raw.enabled,
            };
            rules.load(rule).map_err(error)?;
        }
        Ok(Self {
            rules,
            vpns: file.vpns,
            notifications: file.notifications,
            tailscale_on_demand: file.tailscale_on_demand,
        })
    }

    /// Replaces the file atomically, readable only by the user.
    ///
    /// # Errors
    /// The directory or the file cannot be written.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let file = ConfigFile {
            version: VERSION,
            notifications: self.notifications,
            tailscale_on_demand: self.tailscale_on_demand,
            vpns: self.vpns.clone(),
            rules: self
                .rules
                .iter()
                .map(|r| RuleEntry {
                    id: r.id,
                    target: r.target.to_string(),
                    vpn: r.via.vpn().cloned(),
                    tailscale: r.via.tailscale().cloned(),
                    enabled: r.enabled,
                })
                .collect(),
        };
        let text = toml::to_string_pretty(&file).map_err(io::Error::other)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        // Temporary files are created with mode 0600.
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::LocalNet;

    fn sample() -> Config {
        let mut config = Config {
            notifications: false,
            ..Config::default()
        };
        let vpn = VpnId("6f1c2b9a".into());
        for target in [
            "203.0.113.0/24",
            "*.example.com",
            "gone.example.com",
            "build.example.com",
        ] {
            config
                .rules
                .add(target.parse().unwrap(), vpn.clone(), &LocalNet::default())
                .unwrap();
        }
        let ids: Vec<_> = config.rules.iter().map(|r| r.id).collect();
        config.rules.remove(ids[2]);
        config.rules.set_enabled(ids[1], false);
        config.vpns.insert(
            vpn,
            VpnConfig {
                managed: true,
                connect_at_login: true,
                reconnect: false,
                traffic: Traffic::All,
            },
        );
        config
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("splitway/config.toml");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        sample().save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), sample());
    }

    #[test]
    fn save_is_atomic_and_0600() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mut reader = fs::File::open(&path).unwrap();
        sample().save(&path).unwrap();
        // A reader of the old file still sees it whole: the file was replaced, not rewritten.
        assert_eq!(io::read_to_string(&mut reader).unwrap(), "old");
        assert_eq!(Config::load(&path).unwrap(), sample());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_config_is_untouched() {
        let rule = |id: u32, target: &str| {
            format!("[[rules]]\nid = {id}\ntarget = \"{target}\"\nvpn = \"x\"\n")
        };
        for text in [
            "not toml".to_owned(),
            "version = 2\n".to_owned(),
            "version = 1\nsurprise = true\n".to_owned(),
            format!("version = 1\n{}", rule(1, "0.0.0.0/0")),
            format!(
                "version = 1\n{}{}",
                rule(1, "a.example.com"),
                rule(2, "A.example.com")
            ),
            format!(
                "version = 1\n{}{}",
                rule(1, "a.example.com"),
                rule(1, "b.example.com")
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, &text).unwrap();
            assert!(Config::load(&path).is_err(), "accepted {text:?}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn files_from_before_traffic_could_be_chosen_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text =
            "version = 1\n[vpns.x]\nmanaged = true\nconnect_at_login = true\nreconnect = true\n";
        fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.vpns[&VpnId("x".into())].traffic, Traffic::Chosen);
    }

    #[test]
    fn a_rule_goes_through_a_vpn_or_a_tailscale_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut config = Config {
            tailscale_on_demand: false,
            ..Config::default()
        };
        let (target, home) = ("a.example.com".parse().unwrap(), TsProfileId("home".into()));
        config
            .rules
            .add(target, home, &LocalNet::default())
            .unwrap();
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
        for via in ["", "vpn = \"x\"\ntailscale = \"y\"\n"] {
            let text = format!("version = 1\n[[rules]]\nid = 1\ntarget = \"a.example.com\"\n{via}");
            fs::write(&path, text).unwrap();
            assert!(
                matches!(Config::load(&path), Err(ConfigError::Rule(..))),
                "{via}"
            );
        }
    }
}
