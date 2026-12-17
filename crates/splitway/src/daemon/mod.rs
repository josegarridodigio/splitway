//! The daemon: keeps the system's routes in step with the user's rules.

mod check;
mod cleanup;
mod commands;
mod engine;
mod health;
mod kernel;
mod policy;
mod reconnect;
mod state;
mod system;
mod tailscale;
mod view;
mod vpn;

use std::{fmt, net::IpAddr, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use ipnet::IpNet;
use serde::Serialize;
use splitway_api::{Activity, Cause, Origin};
use splitway_core::{Config, DomainName, RuleId, Traffic, VpnConfig, VpnId, Warning};
use splitway_dns::Upstream;
use splitway_nm::{Network, NmError, Permissions};
use splitway_tailscale::{Tailscale, TsError, TsProfileId, TsStatus};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    time::timeout,
};

pub use cleanup::{CleanupError, cleanup, remove_dns};
pub use kernel::{Kernel, Netlink};
pub use policy::DaemonPolicy;

/// How long the first look may take.
const STARTING: Duration = Duration::from_secs(15);

/// A change the user, the CLI or an agent asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    AddRule {
        target: String,
        vpn: VpnId,
    },
    RemoveRule(RuleId),
    /// Puts back the last removed rule.
    UndoRemove,
    SetRuleEnabled(RuleId, bool),
    SetVpnOn(VpnId, bool),
    SetVpnConfig(VpnId, VpnConfig),
    SetVpnTraffic(VpnId, Traffic),
    SetNotifications(bool),
    SetTailscaleOn(bool),
    SwitchTailscale(TsProfileId),
    /// Replaces rules, VPN settings and notifications in one step.
    ApplyConfig {
        rules: Vec<(String, VpnId, bool)>,
        vpns: Vec<(VpnId, VpnConfig)>,
        notifications: bool,
    },
}

/// A command and how to treat it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub command: Command,
    pub origin: Origin,
    /// Only say what would happen.
    pub dry_run: bool,
    /// The user knows it can cut connectivity.
    pub confirmed: bool,
}

/// What a command did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// False when things were already as asked.
    pub changed: bool,
    pub rule: Option<RuleId>,
    pub warnings: Vec<Warning>,
    /// True when nothing was done because it was only a rehearsal.
    pub dry_run: bool,
    /// How it can cut connectivity, if it can.
    pub risk: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0} is already in the list, for another VPN")]
    Duplicate(String),
    #[error("only Tailscale reaches {0}")]
    OnlyTailscale(String),
    #[error("there is no such VPN")]
    UnknownVpn,
    #[error("Splitway does not manage this VPN")]
    NotManaged,
    #[error("{0} runs over PPP, and Splitway cannot change the routes of such a VPN")]
    Unsupported(String),
    #[error("there is no such rule")]
    UnknownRule,
    #[error("there is no removed rule to bring back")]
    NothingToUndo,
    #[error("the configuration could not be saved: {0}")]
    Storage(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Tailscale(String),
    #[error("this user may not control Tailscale")]
    TailscaleReadOnly,
    #[error("there is no such Tailscale profile")]
    UnknownProfile,
    /// Holds the risk.
    #[error("this needs confirmation: {0}")]
    NeedsConfirmation(String),
    #[error("the daemon is stopping")]
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleState {
    Disabled,
    /// Every known address was confirmed by the kernel to use the VPN.
    ViaVpn,
    /// The VPN is down or not managed: the destination goes out directly.
    Direct,
    /// The VPN is down, but another one carries the destination.
    OtherVpn,
    /// No address is known yet, or its route is not in place yet.
    Pending,
    Conflict,
    /// Tailscale takes the destination before Splitway can.
    Shadowed,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum VpnHealth {
    Off,
    Connecting,
    /// Asked to disconnect, and not down yet.
    Disconnecting,
    NeedsAuth,
    Healthy,
    /// Connected, but nothing comes back through it.
    Unresponsive,
    AuthFailed,
    /// On, but over PPP: its routes cannot be changed.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VpnView {
    pub id: VpnId,
    pub name: String,
    #[serde(flatten)]
    pub config: VpnConfig,
    /// Whether it can be managed. Not over PPP.
    pub supported: bool,
    pub health: VpnHealth,
    /// The kernel confirmed that all traffic goes through it.
    pub carries_all: bool,
    pub interface: Option<String>,
    /// Routes the server asked for: they use this VPN without any rule.
    pub pushed: Vec<IpNet>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleView {
    pub id: RuleId,
    pub target: String,
    pub vpn: VpnId,
    pub enabled: bool,
    pub state: RuleState,
    /// Why it is in that state, when there is something to explain.
    pub cause: Option<Cause>,
    pub addresses: Vec<IpAddr>,
}

/// Everything a user interface needs to draw.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub vpns: Vec<VpnView>,
    pub rules: Vec<RuleView>,
    /// Absent when Tailscale is not installed.
    pub tailscale: Option<TsStatus>,
    /// The interface unlisted traffic leaves through.
    pub direct_interface: Option<String>,
    pub notifications: bool,
    /// Whether a removed rule can be brought back.
    pub can_undo: bool,
}

/// Something worth interrupting the user for. Holds the VPN's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    VpnLost(String),
    VpnBack(String),
    AuthFailed(String),
    /// Someone connected it from outside, so now it carries all traffic.
    AllTraffic(String),
}

/// DNS work the daemon starts by itself.
#[async_trait]
pub trait Resolver: Send + Sync {
    /// Whether the VPN's own servers answer.
    async fn alive(&self, upstream: &Upstream) -> bool;

    /// Resolves a listed name again. What it finds arrives through the policy.
    async fn refresh(&self, name: &DomainName);

    /// The addresses of a name, resolved as any program would see it.
    async fn lookup(&self, name: &DomainName) -> Vec<IpAddr>;
}

/// The parts of the system the daemon works with.
#[derive(Clone)]
pub struct System {
    pub network: Arc<dyn Network>,
    pub kernel: Arc<dyn Kernel>,
    pub tailscale: Arc<dyn Tailscale>,
    /// Names the login session, if there is one. A VPN turned off by hand
    /// stays off until the next.
    pub session: Option<String>,
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System").finish_non_exhaustive()
    }
}

/// Where the daemon keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub state: PathBuf,
}

/// Where the answer to a command goes.
type Reply = oneshot::Sender<Result<Outcome, CommandError>>;

/// What the engine receives from outside.
#[derive(Debug)]
enum Input {
    Request(Request, Reply),
    History(oneshot::Sender<Vec<Activity>>),
    ClearHistory(oneshot::Sender<()>),
    Learned(
        RuleId,
        Vec<(IpAddr, std::time::Duration)>,
        oneshot::Sender<()>,
    ),
    Probed {
        vpn: VpnId,
        device: String,
        alive: bool,
    },
    Suspending(bool),
    Tailscale {
        /// Which request this answers; older answers are out of date.
        turn: u64,
        status: Result<TsStatus, TsError>,
        /// The action that was carried out first, and who is waiting for it.
        action: Option<Box<tailscale::Finished>>,
    },
}

/// A running daemon.
#[derive(Clone)]
pub struct Handle {
    input: mpsc::Sender<Input>,
    /// Apart, so that nothing that waits in the other goes before it.
    stop: mpsc::Sender<oneshot::Sender<()>>,
    network: Arc<dyn Network>,
    snapshot: watch::Receiver<Snapshot>,
    notices: broadcast::Sender<Notice>,
    policy: DaemonPolicy,
    resolver: Arc<dyn Resolver>,
    kernel: Arc<dyn Kernel>,
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct Daemon;

impl Daemon {
    /// Starts the daemon with a configuration already loaded.
    pub fn spawn(
        config: Config,
        system: System,
        resolver: impl FnOnce(DaemonPolicy) -> Arc<dyn Resolver>,
        paths: Paths,
    ) -> Handle {
        let (input, inbox) = mpsc::channel(64);
        let (stop, stopping) = mpsc::channel(1);
        let network = system.network.clone();
        let (publish, snapshot) = watch::channel(Snapshot::default());
        let (notices, _) = broadcast::channel(16);
        let policy = DaemonPolicy::new(&input);
        let resolver = resolver(policy.clone());
        let kernel = system.kernel.clone();
        let outside = engine::Outside {
            system,
            resolver: resolver.clone(),
        };
        let outputs = engine::Outputs {
            input: input.downgrade(),
            publish,
            notices: notices.clone(),
            policy: policy.clone(),
        };
        tokio::spawn(engine::run(
            config, outside, outputs, inbox, stopping, paths,
        ));
        Handle {
            input,
            stop,
            network,
            snapshot,
            notices,
            policy,
            resolver,
            kernel,
        }
    }
}

impl Handle {
    /// Applies a change without asking for confirmation. The snapshot already shows it when this returns.
    ///
    /// # Errors
    /// The change is not valid or could not be made. Nothing changed then.
    pub async fn send(&self, command: Command) -> Result<Outcome, CommandError> {
        let request = Request {
            command,
            origin: Origin::Other,
            dry_run: false,
            confirmed: true,
        };
        self.request(request).await
    }

    /// Asks for a change on behalf of someone.
    ///
    /// # Errors
    /// The change is not valid, was not confirmed or could not be made.
    pub async fn request(&self, request: Request) -> Result<Outcome, CommandError> {
        let (reply, answer) = oneshot::channel();
        let sent = self.input.send(Input::Request(request, reply)).await;
        sent.map_err(|_| CommandError::Stopped)?;
        answer.await.map_err(|_| CommandError::Stopped)?
    }

    /// The latest changes, the newest first.
    pub async fn history(&self) -> Vec<Activity> {
        let (reply, answer) = oneshot::channel();
        let _ = self.input.send(Input::History(reply)).await;
        answer.await.unwrap_or_default()
    }

    /// Forgets the latest changes.
    pub async fn clear_history(&self) {
        let (reply, done) = oneshot::channel();
        let _ = self.input.send(Input::ClearHistory(reply)).await;
        let _ = done.await;
    }

    pub fn snapshot(&self) -> watch::Receiver<Snapshot> {
        self.snapshot.clone()
    }

    pub fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    pub fn policy(&self) -> DaemonPolicy {
        self.policy.clone()
    }

    /// What this process may do. Another one, as in an SSH session, can get a
    /// different answer.
    ///
    /// # Errors
    /// NetworkManager did not answer.
    pub async fn permissions(&self) -> Result<Permissions, NmError> {
        self.network.permissions().await
    }

    /// Waits until the daemon has looked around for the first time: before that
    /// it knows of no VPN. Not for ever, because then it has to say what is wrong.
    pub async fn started(&self) {
        // It answers nothing until then, so any question does.
        let _ = timeout(STARTING, self.history()).await;
    }

    /// Tells the daemon the machine is about to sleep, or has woken up.
    pub async fn suspending(&self, suspending: bool) {
        let _ = self.input.send(Input::Suspending(suspending)).await;
    }

    /// Stops the daemon and removes the DNS device, so that names resolve as usual.
    pub async fn shutdown(self) {
        let (done, finished) = oneshot::channel();
        if self.stop.send(done).await.is_ok() {
            let _ = finished.await;
        }
    }
}
