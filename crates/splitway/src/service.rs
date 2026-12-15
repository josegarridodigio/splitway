//! The daemon as a program: buses, signals, sleep and the DNS responder.

use std::{
    env,
    fs::{File, TryLockError},
    io,
    net::IpAddr,
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use futures_util::StreamExt;
use splitway_core::{Config, DomainName};
use splitway_dns::{Responder, Upstream, open_tun, probe, serve};
use splitway_nm::{DNS_TUN, NetworkManager, RESPONDER_ADDRESS};
use splitway_tailscale::TailscaleCli;
use tokio::{
    signal::unix::{SignalKind, signal},
    time::sleep,
};
use tracing::{error, info, warn};
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, message};

use crate::{
    bus,
    daemon::{Daemon, DaemonPolicy, Handle, Netlink, Paths, Resolver, System},
};

/// The user has to fix the configuration, so restarting would not help.
const INVALID_CONFIGURATION: u8 = 78;

/// Resolves through the same responder that serves every program.
struct OwnResponder(Arc<Responder<DaemonPolicy>>);

#[async_trait]
impl Resolver for OwnResponder {
    async fn alive(&self, upstream: &Upstream) -> bool {
        probe(upstream).await
    }

    async fn refresh(&self, name: &DomainName) {
        self.0.lookup(name).await;
    }

    async fn lookup(&self, name: &DomainName) -> Vec<IpAddr> {
        self.0.lookup(name).await
    }
}

/// Runs until it is told to stop.
pub async fn run() -> ExitCode {
    match start().await {
        Ok(code) => code,
        Err(error) => {
            error!(%error, "the daemon cannot run");
            ExitCode::FAILURE
        }
    }
}

async fn start() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let paths = Paths::of_user()?;
    let config = match Config::load(&paths.config) {
        Ok(config) => config,
        Err(error) => {
            // Running with the defaults would replace the user's file at the first change.
            error!(%error, file = %paths.config.display(), "fix or remove the configuration");
            return Ok(ExitCode::from(INVALID_CONFIGURATION));
        }
    };
    let session = Connection::session().await?;
    // The lock decides; the name tells a daemon started by other means.
    let lock = lock()?;
    if lock.is_none() || bus::is_claimed(&session).await? {
        error!("another Splitway daemon is already running");
        return Ok(ExitCode::FAILURE);
    }
    let system_bus = Connection::system().await?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    let system = System {
        network: Arc::new(NetworkManager::new(system_bus.clone())),
        kernel: Arc::new(Netlink),
        tailscale: Arc::new(TailscaleCli::default()),
        session: login_session(&session).await,
    };
    let mut responder = None;
    let handle = Daemon::spawn(
        config,
        system,
        |policy| {
            let shared = Arc::new(Responder::new(policy));
            responder = Some(shared.clone());
            Arc::new(OwnResponder(shared))
        },
        paths,
    );
    if let Some(responder) = responder {
        tokio::spawn(answer_dns(responder));
    }
    tokio::spawn(follow_sleep(system_bus, handle.clone()));
    handle.started().await;
    // The name comes last: for systemd and for clients it means "ready".
    bus::serve(&session, handle.clone()).await?;
    if !bus::claim_name(&session).await? {
        error!("another program has taken the name of Splitway on the bus");
        handle.shutdown().await;
        return Ok(ExitCode::FAILURE);
    }
    info!("ready");

    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        () = session.closed() => {}
    }
    info!("stopping");
    handle.shutdown().await;
    Ok(ExitCode::SUCCESS)
}

/// What tells this login from the next one.
async fn login_session(bus: &Connection) -> Option<String> {
    let systemd = Some("org.freedesktop.systemd1");
    let (manager, unit) = (
        "org.freedesktop.systemd1.Manager",
        "org.freedesktop.systemd1.Unit",
    );
    let target = &("graphical-session.target",);
    let at = "/org/freedesktop/systemd1";
    let reply = bus
        .call_method(systemd, at, Some(manager), "GetUnit", target)
        .await
        .ok()?;
    let path: OwnedObjectPath = reply.body().deserialize().ok()?;
    let get = Some("org.freedesktop.DBus.Properties");
    let reply = bus
        .call_method(systemd, &path, get, "Get", &(unit, "InvocationID"))
        .await
        .ok()?;
    let value: OwnedVariant = reply.body().deserialize().ok()?;
    let id = Vec::<u8>::try_from(value).ok()?;
    let id: [u8; 16] = id.try_into().ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(id)))
}

/// Makes sure only one daemon of this user touches the network. The lock lasts
/// as long as the file, even if the process is killed.
fn lock() -> io::Result<Option<File>> {
    let directory = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    let name = format!("splitway-{}.lock", nix::unistd::getuid());
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join(name))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Serves the DNS device whenever it exists. The engine creates it and takes
/// it away as rules come and go.
async fn answer_dns(responder: Arc<Responder<DaemonPolicy>>) {
    loop {
        if let Ok(device) = open_tun(DNS_TUN) {
            info!("answering DNS");
            if let Err(error) = serve(device, RESPONDER_ADDRESS, responder.clone()).await {
                info!(%error, "the DNS device is gone");
            }
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// Tells the daemon when the machine goes to sleep and wakes up.
async fn follow_sleep(system: Connection, handle: Handle) {
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .sender("org.freedesktop.login1")
        .interface("org.freedesktop.login1.Manager")
        .member("PrepareForSleep")
        .build();
    let signals = match rule {
        Ok(rule) => MessageStream::for_match_rule(rule, &system, None).await,
        Err(error) => Err(error),
    };
    let mut signals = match signals {
        Ok(signals) => signals,
        Err(error) => {
            warn!(%error, "sleep will not be noticed");
            return;
        }
    };
    while let Some(Ok(signal)) = signals.next().await {
        if let Ok(about_to_sleep) = signal.body().deserialize::<bool>() {
            handle.suspending(about_to_sleep).await;
        }
    }
}
