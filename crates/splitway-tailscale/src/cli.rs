//! Tailscale through its own command.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
    process::{Output, Stdio},
    time::Duration,
};

use async_trait::async_trait;
use ipnet::IpNet;
use nix::unistd::{User, getuid};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{process::Command, time::timeout};
use tracing::debug;

use crate::{Tailscale, TsError, TsProfile, TsProfileId, TsState, TsStatus};

const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const ACTION_TIMEOUT: Duration = Duration::from_secs(15);

/// The `tailscale` command.
#[derive(Debug, Clone)]
pub struct TailscaleCli {
    program: PathBuf,
}

impl Default for TailscaleCli {
    fn default() -> Self {
        Self::with_program("tailscale")
    }
}

// Only the fields that are used. Keys and addresses of people stay unread.

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(default)]
    peer: Option<BTreeMap<String, Peer>>,
    #[serde(default)]
    current_tailnet: Option<Tailnet>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Peer {
    host_name: String,
    #[serde(default)]
    exit_node: bool,
    #[serde(default)]
    primary_routes: Option<Vec<IpNet>>,
}

#[derive(Deserialize)]
struct Tailnet {
    #[serde(rename = "MagicDNSSuffix", default)]
    suffix: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case", default)]
struct Preferences {
    accept_dns: bool,
    accept_routes: bool,
    exit_node: String,
    operator: String,
}

#[derive(Deserialize, Default)]
struct Dns {
    #[serde(rename = "SplitDNSRoutes", default)]
    routes: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct Login {
    id: String,
    #[serde(default)]
    nickname: String,
    tailnet: String,
    account: String,
    selected: bool,
}

impl TailscaleCli {
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    async fn run(&self, arguments: &[&str], limit: Duration) -> Result<Output, TsError> {
        let mut command = Command::new(&self.program);
        command
            .args(arguments)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = timeout(limit, command.output())
            .await
            .map_err(|_| TsError::Timeout)?;
        let output = output.map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => TsError::NotInstalled,
            _ => TsError::Failed(error.to_string()),
        })?;
        if output.status.success() {
            return Ok(output);
        }
        // The first line says what happened; the rest suggests using sudo.
        let message = String::from_utf8_lossy(&output.stderr);
        let reason = message.lines().find(|line| !line.trim().is_empty());
        Err(TsError::Failed(
            reason
                .unwrap_or("it refused without a reason")
                .trim()
                .to_owned(),
        ))
    }

    async fn query<T: DeserializeOwned>(&self, arguments: &[&str]) -> Result<T, TsError> {
        let output = self.run(arguments, QUERY_TIMEOUT).await?;
        serde_json::from_slice(&output.stdout).map_err(|error| {
            debug!(%error, ?arguments, "unknown output");
            TsError::Format
        })
    }
}

#[async_trait]
impl Tailscale for TailscaleCli {
    async fn status(&self) -> Result<TsStatus, TsError> {
        let (status, preferences, dns, accounts) = tokio::join!(
            self.query::<Status>(&["status", "--json"]),
            self.query::<Preferences>(&["get", "--json"]),
            self.query::<Dns>(&["dns", "status", "--json"]),
            self.query::<Vec<Login>>(&["switch", "--list", "--json"]),
        );
        let status = status?;
        // Without the rest there is less to explain, but nothing breaks.
        let preferences = preferences.unwrap_or_default();
        let state = match status.backend_state.as_str() {
            "Running" => TsState::Running,
            "Stopped" => TsState::Stopped,
            "NeedsLogin" | "NeedsMachineAuth" | "InUseOtherUser" => TsState::NeedsLogin,
            _ => TsState::Starting,
        };
        let own = status.current_tailnet.map(|tailnet| tailnet.suffix);
        let own = own.filter(|suffix| !suffix.is_empty());
        let mut result = TsStatus {
            state,
            tailnet: own.clone(),
            can_switch: accounts.is_ok(),
            profiles: profiles(&accounts.unwrap_or_default()),
            can_control: is_operator(&preferences.operator),
            exit_node: None,
            routes: Vec::new(),
            dns_suffixes: Vec::new(),
        };
        if state != TsState::Running {
            return Ok(result);
        }
        let peers: Vec<Peer> = status.peer.unwrap_or_default().into_values().collect();
        if !preferences.exit_node.is_empty() {
            let node = peers
                .iter()
                .find(|peer| peer.exit_node)
                .map(|peer| peer.host_name.clone());
            result.exit_node = Some(node.unwrap_or(preferences.exit_node));
        }
        if preferences.accept_routes {
            let routes = peers
                .into_iter()
                .filter_map(|peer| peer.primary_routes)
                .flatten();
            // A default route here only means the peer offers to be an exit node.
            result.routes = routes.filter(|route| route.prefix_len() > 0).collect();
        }
        if preferences.accept_dns {
            let split = dns
                .unwrap_or_default()
                .routes
                .unwrap_or_default()
                .into_keys();
            let suffixes: BTreeSet<_> = split
                .chain(own)
                .filter_map(|name| name.parse().ok())
                .collect();
            result.dns_suffixes = suffixes.into_iter().collect();
        }
        Ok(result)
    }

    async fn set_up(&self, on: bool) -> Result<(), TsError> {
        // The risk of cutting an SSH session was confirmed before getting here.
        let arguments: &[&str] = if on {
            // Without options: with any, it wants to be told every setting again.
            &["up"]
        } else {
            &["down", "--accept-risk=lose-ssh"]
        };
        self.run(arguments, ACTION_TIMEOUT).await.map(drop)
    }

    async fn switch(&self, id: &TsProfileId) -> Result<(), TsError> {
        if id.0.is_empty() || !id.0.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(TsError::Failed("invalid profile".to_owned()));
        }
        let result = self.run(&["switch", &id.0], ACTION_TIMEOUT).await;
        // Its exit status only says whether Tailscale is on afterwards, so what
        // counts is where it ended.
        let logins: Vec<Login> = self.query(&["switch", "--list", "--json"]).await?;
        let active = logins.iter().find(|login| login.selected);
        match (active, result) {
            (Some(active), _) if active.id == id.0 => Ok(()),
            (_, Err(error)) => Err(error),
            (_, Ok(_)) => Err(TsError::Replaced),
        }
    }
}

fn profiles(logins: &[Login]) -> Vec<TsProfile> {
    let profile = |login: &Login| TsProfile {
        id: TsProfileId(login.id.clone()),
        label: label(login, logins),
        shared_label: twins(login, logins).then(|| login.name().to_owned()),
        active: login.selected,
    };
    logins.iter().map(profile).collect()
}

/// The shortest name that tells a profile from the others. The same account
/// can be logged in twice, and then only the id differs.
fn label(login: &Login, all: &[Login]) -> String {
    let name = login.name();
    let alike = || all.iter().filter(|other| other.name() == name);
    if alike().count() == 1 {
        return name.to_owned();
    }
    let mut details = Vec::new();
    if login.account != name {
        details.push(login.account.as_str());
    }
    if twins(login, all) {
        details.push(&login.id);
    }
    format!("{name} ({})", details.join(", "))
}

/// Whether another profile has the same name and account.
fn twins(login: &Login, all: &[Login]) -> bool {
    let same = |other: &&Login| other.name() == login.name() && other.account == login.account;
    all.iter().filter(same).count() > 1
}

impl Login {
    /// Tailscale fills the nickname with the account until the user picks one.
    fn name(&self) -> &str {
        let chosen = !self.nickname.is_empty() && self.nickname != self.account;
        if chosen {
            &self.nickname
        } else {
            &self.tailnet
        }
    }
}

/// Tailscale obeys root and one user of its choice.
fn is_operator(operator: &str) -> bool {
    let uid = getuid();
    let user = User::from_uid(uid).ok().flatten();
    uid.is_root() || user.is_some_and(|user| user.name == operator)
}
