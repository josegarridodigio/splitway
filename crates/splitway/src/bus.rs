//! The daemon on the session bus.

use std::collections::HashMap;

use serde::Serialize;
use splitway_api::{
    API, Activity, BUS_NAME, Change, ConfigDocument, ErrorCode, History, OBJECT, Origin,
    Permissions, Rule, RuleDocument, RuleState, Status, Tailscale, TailscaleProfile,
    TailscaleState, Vpn, VpnDocument, VpnHealth,
};
use splitway_core::{RuleId, Traffic, VpnConfig, VpnId, Warning};
use splitway_tailscale::{TsProfileId, TsState, TsStatus};
use tokio::sync::broadcast::error::RecvError;
use zbus::{
    Connection, DBusError, OwnedVariant,
    fdo::{RequestNameFlags, RequestNameReply},
    interface,
    object_server::SignalEmitter,
};

use crate::daemon::{self, Command, CommandError, Handle, Notice, Outcome, Request, Snapshot};

type Options = HashMap<String, OwnedVariant>;

#[derive(Debug, DBusError)]
#[zbus(prefix = "io.github.josegarridodigio.Splitway1.Error")]
enum BusError {
    #[zbus(error)]
    Bus(zbus::Error),
    Invalid(String),
    Forbidden(String),
    OnlyTailscale(String),
    Duplicate(String),
    UnknownVpn(String),
    UnknownRule(String),
    UnknownProfile(String),
    NothingToUndo(String),
    NotManaged(String),
    Unsupported(String),
    NotAllowed(String),
    NeedsConfirmation(String),
    NotRunning(String),
    Storage(String),
    Network(String),
    Tailscale(String),
    Internal(String),
}

impl CommandError {
    /// The stable name of the problem.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Invalid(_) => ErrorCode::Invalid,
            Self::Forbidden(_) => ErrorCode::Forbidden,
            Self::Duplicate(_) => ErrorCode::Duplicate,
            Self::OnlyTailscale(_) => ErrorCode::OnlyTailscale,
            Self::UnknownVpn => ErrorCode::UnknownVpn,
            Self::NotManaged => ErrorCode::NotManaged,
            Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::UnknownRule => ErrorCode::UnknownRule,
            Self::UnknownProfile => ErrorCode::UnknownProfile,
            Self::NothingToUndo => ErrorCode::NothingToUndo,
            Self::TailscaleReadOnly => ErrorCode::NotAllowed,
            Self::NeedsConfirmation(_) => ErrorCode::NeedsConfirmation,
            Self::Stopped => ErrorCode::NotRunning,
            Self::Storage(_) => ErrorCode::Storage,
            Self::Network(_) => ErrorCode::Network,
            Self::Tailscale(_) => ErrorCode::Tailscale,
        }
    }
}

impl From<CommandError> for BusError {
    fn from(error: CommandError) -> Self {
        let text = error.to_string();
        match error.code() {
            ErrorCode::Invalid => Self::Invalid(text),
            ErrorCode::Forbidden => Self::Forbidden(text),
            ErrorCode::Duplicate => Self::Duplicate(text),
            ErrorCode::OnlyTailscale => Self::OnlyTailscale(text),
            ErrorCode::UnknownVpn => Self::UnknownVpn(text),
            ErrorCode::UnknownRule => Self::UnknownRule(text),
            ErrorCode::UnknownProfile => Self::UnknownProfile(text),
            ErrorCode::NothingToUndo => Self::NothingToUndo(text),
            ErrorCode::NotManaged => Self::NotManaged(text),
            ErrorCode::Unsupported => Self::Unsupported(text),
            ErrorCode::NotAllowed => Self::NotAllowed(text),
            ErrorCode::NeedsConfirmation => Self::NeedsConfirmation(text),
            ErrorCode::NotRunning => Self::NotRunning(text),
            ErrorCode::Storage => Self::Storage(text),
            ErrorCode::Network => Self::Network(text),
            ErrorCode::Tailscale => Self::Tailscale(text),
            ErrorCode::Internal => Self::Internal(text),
        }
    }
}

struct Service {
    handle: Handle,
}

#[interface(name = "io.github.josegarridodigio.Splitway1")]
impl Service {
    fn get_state(&self) -> Result<String, BusError> {
        json(&status(&self.handle.snapshot().borrow()))
    }

    async fn check(&self, destination: String) -> Result<String, BusError> {
        json(&self.handle.check(&destination).await?)
    }

    async fn clear_history(&self) -> Result<String, BusError> {
        self.handle.clear_history().await;
        json(&History {
            api: API,
            changes: vec![],
        })
    }

    async fn get_permissions(&self) -> Result<String, BusError> {
        let found = self.handle.permissions().await;
        let found = found.map_err(|error| BusError::Network(error.to_string()))?;
        json(&Permissions {
            own: found.own,
            shared: found.shared,
        })
    }

    async fn get_history(&self) -> Result<String, BusError> {
        let changes: Vec<Activity> = self.handle.history().await;
        json(&History { api: API, changes })
    }

    fn export_config(&self) -> Result<String, BusError> {
        json(&export(&self.handle.snapshot().borrow()))
    }

    async fn add_rule(
        &self,
        target: String,
        vpn: String,
        options: Options,
    ) -> Result<String, BusError> {
        let vpn = self.vpn(&vpn)?;
        self.change(Command::AddRule { target, vpn }, &options)
            .await
    }

    async fn remove_rule(&self, id: u64, options: Options) -> Result<String, BusError> {
        self.change(Command::RemoveRule(RuleId(id)), &options).await
    }

    async fn undo_remove(&self, options: Options) -> Result<String, BusError> {
        self.change(Command::UndoRemove, &options).await
    }

    async fn set_rule_enabled(
        &self,
        id: u64,
        enabled: bool,
        options: Options,
    ) -> Result<String, BusError> {
        self.change(Command::SetRuleEnabled(RuleId(id), enabled), &options)
            .await
    }

    async fn set_vpn_on(
        &self,
        vpn: String,
        on: bool,
        options: Options,
    ) -> Result<String, BusError> {
        let vpn = self.vpn(&vpn)?;
        self.change(Command::SetVpnOn(vpn, on), &options).await
    }

    async fn set_vpn_config(
        &self,
        vpn: String,
        managed: bool,
        connect_at_login: bool,
        reconnect: bool,
        options: Options,
    ) -> Result<String, BusError> {
        let vpn = self.vpn(&vpn)?;
        let current = self.handle.snapshot();
        let current = current
            .borrow()
            .vpns
            .iter()
            .find(|v| v.id == vpn)
            .map(|v| v.config.traffic);
        // Leaving it alone also ends carrying everything.
        let traffic = current.filter(|_| managed).unwrap_or_default();
        let config = VpnConfig {
            managed,
            connect_at_login,
            reconnect,
            traffic,
        };
        self.change(Command::SetVpnConfig(vpn, config), &options)
            .await
    }

    async fn set_vpn_all_traffic(
        &self,
        vpn: String,
        all: bool,
        options: Options,
    ) -> Result<String, BusError> {
        let vpn = self.vpn(&vpn)?;
        let traffic = if all { Traffic::All } else { Traffic::Chosen };
        self.change(Command::SetVpnTraffic(vpn, traffic), &options)
            .await
    }

    async fn set_notifications(&self, on: bool, options: Options) -> Result<String, BusError> {
        self.change(Command::SetNotifications(on), &options).await
    }

    async fn set_tailscale_on(&self, on: bool, options: Options) -> Result<String, BusError> {
        self.change(Command::SetTailscaleOn(on), &options).await
    }

    async fn switch_tailscale(&self, id: String, options: Options) -> Result<String, BusError> {
        self.change(Command::SwitchTailscale(TsProfileId(id)), &options)
            .await
    }

    async fn apply_config(&self, document: String, options: Options) -> Result<String, BusError> {
        let document: ConfigDocument = serde_json::from_str(&document).map_err(|error| {
            BusError::Invalid(format!("the configuration is not valid: {error}"))
        })?;
        if document.api != API {
            let reason = format!("the configuration has version {}, not {API}", document.api);
            return Err(BusError::Invalid(reason));
        }
        let mut rules = Vec::new();
        for RuleDocument {
            target,
            vpn,
            enabled,
        } in document.rules
        {
            rules.push((target, self.vpn(&vpn)?, enabled));
        }
        let mut vpns = Vec::new();
        for VpnDocument {
            vpn,
            managed,
            connect_at_login,
            reconnect,
            traffic,
        } in document.vpns
        {
            let traffic = match traffic {
                splitway_api::Traffic::All if managed => Traffic::All,
                _ => Traffic::Chosen,
            };
            vpns.push((
                self.vpn(&vpn)?,
                VpnConfig {
                    managed,
                    connect_at_login,
                    reconnect,
                    traffic,
                },
            ));
        }
        let notifications = document.notifications;
        self.change(
            Command::ApplyConfig {
                rules,
                vpns,
                notifications,
            },
            &options,
        )
        .await
    }

    #[zbus(signal)]
    async fn state_changed(emitter: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;

    /// `kind` is `vpn-lost`, `vpn-back`, `auth-failed` or `all-traffic`.
    #[zbus(signal)]
    async fn notice(emitter: &SignalEmitter<'_>, kind: &str, vpn: &str) -> zbus::Result<()>;
}

impl Service {
    async fn change(&self, command: Command, options: &Options) -> Result<String, BusError> {
        let flag = |name: &str| match options.get(name) {
            None => Ok(false),
            Some(value) => bool::try_from(&**value)
                .map_err(|_| BusError::Invalid(format!("the option {name:?} must be a boolean"))),
        };
        let origin = match options
            .get("origin")
            .and_then(|o| <&str>::try_from(&**o).ok())
        {
            Some("menu") => Origin::Menu,
            Some("cli") => Origin::Cli,
            Some("mcp") => Origin::Mcp,
            _ => Origin::Other,
        };
        let (dry_run, confirmed) = (flag("dry-run")?, flag("confirmed")?);
        let request = Request {
            command,
            origin,
            dry_run,
            confirmed,
        };
        let Outcome {
            changed,
            rule,
            warnings,
            dry_run,
            risk,
        } = self.handle.request(request).await?;
        let warnings = warnings.iter().map(|warning| match warning {
            Warning::OverlapsLocalSubnet(subnet) => {
                format!("it overlaps the local network {subnet}, which keeps its own addresses")
            }
        });
        json(&Change {
            api: API,
            changed,
            dry_run,
            risk,
            rule: rule.map(|rule| rule.0),
            warnings: warnings.collect(),
        })
    }

    /// Finds a VPN by id or by name. Without either, the only managed one.
    fn vpn(&self, text: &str) -> Result<VpnId, BusError> {
        let snapshot = self.handle.snapshot();
        let vpns = &snapshot.borrow().vpns;
        if let Some(vpn) = vpns.iter().find(|vpn| vpn.id.0 == text) {
            return Ok(vpn.id.clone());
        }
        let candidates = vpns.iter().filter(|vpn| {
            if text.is_empty() {
                vpn.config.managed
            } else {
                vpn.name.eq_ignore_ascii_case(text)
            }
        });
        let candidates: Vec<_> = candidates.collect();
        match (&candidates[..], text) {
            ([vpn], _) => Ok(vpn.id.clone()),
            ([], "") => Err(BusError::UnknownVpn(
                "Splitway manages no VPN yet".to_owned(),
            )),
            ([], _) => Err(BusError::UnknownVpn(format!(
                "there is no VPN called {text:?}"
            ))),
            (_, "") => Err(BusError::UnknownVpn(
                "say which VPN: several are managed".to_owned(),
            )),
            _ => Err(BusError::UnknownVpn(format!(
                "several VPNs are called {text:?}: use an id"
            ))),
        }
    }
}

fn json(value: &impl Serialize) -> Result<String, BusError> {
    serde_json::to_string(value).map_err(|error| BusError::Internal(error.to_string()))
}

/// The daemon's state in its public form.
pub fn status(snapshot: &Snapshot) -> Status {
    let rules = snapshot.rules.iter().map(|rule| Rule {
        id: rule.id.0,
        target: rule.target.clone(),
        vpn: rule.vpn.0.clone(),
        enabled: rule.enabled,
        state: match rule.state {
            daemon::RuleState::Disabled => RuleState::Disabled,
            daemon::RuleState::ViaVpn => RuleState::ViaVpn,
            daemon::RuleState::Direct => RuleState::Direct,
            daemon::RuleState::OtherVpn => RuleState::OtherVpn,
            daemon::RuleState::Pending => RuleState::Pending,
            daemon::RuleState::Conflict => RuleState::Conflict,
            daemon::RuleState::Shadowed => RuleState::Shadowed,
            daemon::RuleState::Error => RuleState::Error,
        },
        cause: rule.cause.clone(),
        detail: rule.cause.as_ref().map(ToString::to_string),
        addresses: rule.addresses.clone(),
    });
    let vpns = snapshot.vpns.iter().map(|vpn| Vpn {
        id: vpn.id.0.clone(),
        name: vpn.name.clone(),
        managed: vpn.config.managed,
        supported: vpn.supported,
        connect_at_login: vpn.config.connect_at_login,
        reconnect: vpn.config.reconnect,
        traffic: traffic(vpn.config.traffic),
        carries_all: vpn.carries_all,
        health: match vpn.health {
            daemon::VpnHealth::Off => VpnHealth::Off,
            daemon::VpnHealth::Connecting => VpnHealth::Connecting,
            daemon::VpnHealth::Disconnecting => VpnHealth::Disconnecting,
            daemon::VpnHealth::NeedsAuth => VpnHealth::NeedsAuth,
            daemon::VpnHealth::Healthy => VpnHealth::Healthy,
            daemon::VpnHealth::Unresponsive => VpnHealth::Unresponsive,
            daemon::VpnHealth::AuthFailed => VpnHealth::AuthFailed,
            daemon::VpnHealth::Unsupported => VpnHealth::Unsupported,
        },
        interface: vpn.interface.clone(),
        pushed: vpn.pushed.iter().map(ToString::to_string).collect(),
    });
    Status {
        api: API,
        rules: rules.collect(),
        vpns: vpns.collect(),
        tailscale: snapshot.tailscale.as_ref().map(tailscale),
        direct_interface: snapshot.direct_interface.clone(),
        notifications: snapshot.notifications,
        can_undo: snapshot.can_undo,
    }
}

fn traffic(traffic: Traffic) -> splitway_api::Traffic {
    match traffic {
        Traffic::All => splitway_api::Traffic::All,
        Traffic::Chosen => splitway_api::Traffic::Chosen,
    }
}

fn tailscale(status: &TsStatus) -> Tailscale {
    let profiles = status.profiles.iter().map(|profile| TailscaleProfile {
        id: profile.id.0.clone(),
        label: profile.label.clone(),
        active: profile.active,
    });
    Tailscale {
        state: match status.state {
            TsState::Stopped => TailscaleState::Stopped,
            TsState::Stopping => TailscaleState::Stopping,
            TsState::NeedsLogin => TailscaleState::NeedsLogin,
            TsState::Starting => TailscaleState::Starting,
            TsState::Running => TailscaleState::Running,
        },
        profiles: profiles.collect(),
        can_control: status.can_control,
        can_switch: status.can_switch,
        exit_node: status.exit_node.clone(),
        routes: status.routes.iter().map(ToString::to_string).collect(),
        dns_suffixes: status
            .dns_suffixes
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

fn export(snapshot: &Snapshot) -> ConfigDocument {
    let vpns = snapshot
        .vpns
        .iter()
        .filter(|vpn| vpn.config != VpnConfig::default());
    ConfigDocument {
        api: API,
        notifications: snapshot.notifications,
        vpns: vpns
            .map(|vpn| VpnDocument {
                vpn: vpn.id.0.clone(),
                managed: vpn.config.managed,
                connect_at_login: vpn.config.connect_at_login,
                reconnect: vpn.config.reconnect,
                traffic: traffic(vpn.config.traffic),
            })
            .collect(),
        rules: snapshot
            .rules
            .iter()
            .map(|rule| RuleDocument {
                target: rule.target.clone(),
                vpn: rule.vpn.0.clone(),
                enabled: rule.enabled,
            })
            .collect(),
    }
}

/// Whether some daemon already has the name.
///
/// # Errors
/// The bus did not answer.
pub async fn is_claimed(connection: &Connection) -> zbus::Result<bool> {
    let bus = Some("org.freedesktop.DBus");
    let reply =
        connection.call_method(bus, "/org/freedesktop/DBus", bus, "NameHasOwner", &BUS_NAME);
    reply.await?.body().deserialize()
}

/// Takes the daemon's name on the bus.
///
/// # Errors
/// Another daemon has it, or the bus refused.
pub async fn claim_name(connection: &Connection) -> zbus::Result<bool> {
    let flags = RequestNameFlags::DO_NOT_QUEUE;
    match connection.request_name_with_flags(BUS_NAME, flags).await {
        Ok(reply) => Ok(reply == RequestNameReply::PrimaryOwner),
        Err(zbus::Error::NameTaken) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Publishes the daemon's object, and its signals for as long as it runs.
///
/// # Errors
/// The bus refused.
pub async fn serve(connection: &Connection, handle: Handle) -> zbus::Result<()> {
    let mut snapshot = handle.snapshot();
    let mut notices = handle.notices();
    connection
        .object_server()
        .at(OBJECT, Service { handle })
        .await?;
    let states = SignalEmitter::new(connection, OBJECT)?.into_owned();
    tokio::spawn(async move {
        while snapshot.changed().await.is_ok() {
            let state = json(&status(&snapshot.borrow_and_update()));
            if let Ok(state) = state {
                let _ = Service::state_changed(&states, &state).await;
            }
        }
    });
    let emitter = SignalEmitter::new(connection, OBJECT)?.into_owned();
    tokio::spawn(async move {
        loop {
            let (kind, vpn) = match notices.recv().await {
                Ok(Notice::VpnLost(vpn)) => ("vpn-lost", vpn),
                Ok(Notice::VpnBack(vpn)) => ("vpn-back", vpn),
                Ok(Notice::AuthFailed(vpn)) => ("auth-failed", vpn),
                Ok(Notice::AllTraffic(vpn)) => ("all-traffic", vpn),
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let _ = Service::notice(&emitter, kind, &vpn).await;
        }
    });
    Ok(())
}
