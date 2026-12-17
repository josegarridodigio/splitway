//! Finding out what is wrong with an installation.
//!
//! The report is meant to be pasted in public, so it never holds names,
//! addresses, domains or paths of the user.

use std::{env, fmt::Write, fs::OpenOptions, path::Path, process::Stdio, time::Duration};

use splitway_api::{API, Client, DoctorCheck, DoctorReport, Permissions, RuleState, Status};
use splitway_core::Config;
use splitway_nm::{Network, NetworkManager};
use splitway_tailscale::{Tailscale, TailscaleCli, TsError};
use tokio::{process::Command, time::timeout};
use zbus::{Connection, OwnedVariant};

use crate::{daemon::Paths, paths::base};

const EXTENSION: &str = "splitway@josegarridodigio.github.io";
const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";

/// Looks at everything Splitway depends on. Changes nothing.
pub async fn examine() -> DoctorReport {
    let system = Connection::system().await;
    let checks = vec![
        network_manager(system.as_ref().ok()).await,
        permission(system.as_ref().ok()).await,
        resolver(),
        tun(),
        configuration(),
        service().await,
        daemon().await,
        extension().await,
        tailscale().await,
    ];
    DoctorReport {
        api: API,
        healthy: checks.iter().all(|check| check.ok),
        checks,
    }
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> DoctorCheck {
    DoctorCheck {
        name: name.to_owned(),
        ok,
        detail: detail.into(),
    }
}

async fn network_manager(system: Option<&Connection>) -> DoctorCheck {
    let version = async {
        let get = system?.call_method(
            Some(NM),
            NM_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(NM, "Version"),
        );
        let reply = get.await.ok()?;
        String::try_from(reply.body().deserialize::<OwnedVariant>().ok()?).ok()
    };
    match version.await {
        Some(version) => {
            // 1.42 introduced `dns-data`, which the DNS device is made with.
            let mut parts = version
                .split('.')
                .map(|part| part.parse::<u32>().unwrap_or(0));
            let recent = (parts.next(), parts.next()) >= (Some(1), Some(42));
            check(
                "networkmanager",
                recent,
                format!("version {version}, 1.42 or newer is needed"),
            )
        }
        None => check("networkmanager", false, "it is not running"),
    }
}

/// The system decides by who asks and from where, so the daemon's own answer is
/// the one that counts.
async fn permission(system: Option<&Connection>) -> DoctorCheck {
    let daemon = async { Client::connect().await.ok()?.permissions().await.ok() };
    let here = async {
        let nm = NetworkManager::new(system?.clone());
        let found = nm.permissions().await.ok()?;
        Some(Permissions {
            own: found.own,
            shared: found.shared,
        })
    };
    let daemon = daemon.await;
    let remote = env::var_os("SSH_CONNECTION").is_some();
    let (ok, detail) = match (daemon.is_some(), daemon.or(here.await)) {
        (
            _,
            Some(Permissions {
                own: true,
                shared: true,
            }),
        ) => (true, "the network can be changed without a password"),
        (
            _,
            Some(Permissions {
                own: true,
                shared: false,
            }),
        ) => (
            true,
            "enough, except to manage a VPN that is shared with the other users",
        ),
        (false, _) if remote => (
            true,
            "not known: over SSH the answer differs, and the service is not running to ask it",
        ),
        _ => (false, "the network cannot be changed without a password"),
    };
    check("permission", ok, detail)
}

fn resolver() -> DoctorCheck {
    let target = std::fs::canonicalize("/etc/resolv.conf");
    let ok = target.is_ok_and(|path| path == Path::new("/run/systemd/resolve/stub-resolv.conf"));
    let detail = if ok {
        "systemd-resolved is in charge"
    } else {
        "systemd-resolved is not in charge"
    };
    check("dns", ok, detail)
}

fn tun() -> DoctorCheck {
    let ok = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
        .is_ok();
    check(
        "tun",
        ok,
        if ok {
            "available"
        } else {
            "/dev/net/tun cannot be opened"
        },
    )
}

fn configuration() -> DoctorCheck {
    match Paths::of_user().map(|paths| Config::load(&paths.config)) {
        Ok(Ok(config)) => {
            let managed = config.vpns.values().filter(|vpn| vpn.managed).count();
            let detail = format!(
                "{} rules, {managed} managed VPNs",
                config.rules.iter().count()
            );
            check("configuration", true, detail)
        }
        // The error can quote the file, so only its existence is told.
        _ => check(
            "configuration",
            false,
            "it is not valid: see `journalctl --user -u splitway`",
        ),
    }
}

async fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(5), command.output())
        .await
        .ok()?
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn service() -> DoctorCheck {
    let state = output("systemctl", &["--user", "is-active", "splitway.service"]).await;
    let enabled = output("systemctl", &["--user", "is-enabled", "splitway.service"]).await;
    let (state, enabled) = (state.unwrap_or_default(), enabled.unwrap_or_default());
    let detail = format!(
        "{}, {}",
        word(&state, "unknown"),
        word(&enabled, "not installed")
    );
    check("service", state == "active", detail)
}

async fn daemon() -> DoctorCheck {
    let status = match Client::connect().await {
        Ok(client) => client.status().await,
        Err(error) => Err(error),
    };
    match status {
        Ok(status) => answering(&status),
        Err(_) => check("daemon", false, "it does not answer"),
    }
}

fn answering(status: &Status) -> DoctorCheck {
    let broken = status.rules.iter().filter(|r| r.state == RuleState::Error);
    let broken = broken.count();
    // The daemon stops managing these when it starts, unless it was not
    // allowed to. Only how many is told, never their names.
    let over_ppp = status.vpns.iter().filter(|v| v.managed && !v.supported);
    let over_ppp = over_ppp.count();
    let mut detail = format!("it answers, {broken} rules in error");
    if over_ppp > 0 {
        let _ = write!(
            detail,
            ", {over_ppp} managed VPNs over PPP: stop managing them with \
             `splitway vpn set NAME --managed off`"
        );
    }
    check("daemon", broken == 0 && over_ppp == 0, detail)
}

async fn extension() -> DoctorCheck {
    let installed = base("XDG_DATA_HOME", ".local/share")
        .is_ok_and(|data| data.join("gnome-shell/extensions").join(EXTENSION).is_dir());
    if !installed {
        return check("extension", false, "not installed");
    }
    let list = output("gnome-extensions", &["list", "--enabled"])
        .await
        .unwrap_or_default();
    let enabled = list.lines().any(|line| line == EXTENSION);
    let detail = if enabled {
        "enabled"
    } else {
        "installed but not enabled"
    };
    check("extension", enabled, detail)
}

async fn tailscale() -> DoctorCheck {
    match TailscaleCli::default().status().await {
        Ok(status) => {
            let detail = format!("{:?}, {} profiles", status.state, status.profiles.len());
            let known = status.can_switch;
            check(
                "tailscale",
                known,
                if known {
                    detail
                } else {
                    format!("{detail}, unknown format")
                },
            )
        }
        Err(TsError::NotInstalled) => check("tailscale", true, "not installed"),
        Err(error) => check("tailscale", false, error.to_string()),
    }
}

fn word<'a>(text: &'a str, otherwise: &'a str) -> &'a str {
    if text.is_empty() { otherwise } else { text }
}

#[cfg(test)]
mod tests {
    use splitway_api::{Traffic, Vpn, VpnHealth};

    use super::*;

    #[test]
    fn a_managed_vpn_over_ppp_is_a_problem_even_when_it_is_off() {
        let status = |managed, supported| Status {
            api: API,
            rules: vec![],
            vpns: vec![Vpn {
                id: "office".into(),
                name: "Office".into(),
                managed,
                supported,
                connect_at_login: false,
                reconnect: false,
                traffic: Traffic::Chosen,
                carries_all: false,
                health: VpnHealth::Off,
                interface: None,
                pushed: vec![],
            }],
            tailscale: None,
            direct_interface: None,
            notifications: true,
            can_undo: false,
        };
        assert!(answering(&status(true, true)).ok);
        assert!(answering(&status(false, false)).ok);
        let problem = answering(&status(true, false));
        assert!(!problem.ok && problem.detail.contains("--managed off"));
        assert!(!problem.detail.contains("Office"));
    }
}
