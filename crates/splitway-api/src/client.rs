//! A client of the daemon.

use std::{collections::HashMap, time::Duration};

use futures_util::{Stream, StreamExt};
use serde::{Serialize, de::DeserializeOwned};
use splitway_core::Target;
use zbus::{Connection, DynamicType, MatchRule, MessageStream, Variant, message};

use crate::{
    ApiError, BUS_NAME, Change, Check, ConfigDocument, ErrorCode, History, INTERFACE, OBJECT,
    Origin, Permissions, Status, Traffic, privacy::shorten_addresses,
};

/// How a change is asked for.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub origin: Origin,
    /// Only say what would happen.
    pub dry_run: bool,
    /// The user knows it can cut connectivity.
    pub confirmed: bool,
}

/// A change to ask for. VPNs are given by id, or by name if it is unique.
#[derive(Debug, Clone)]
pub enum Call {
    AddRule {
        target: String,
        vpn: String,
    },
    RemoveRule(u64),
    UndoRemove,
    SetRuleEnabled(u64, bool),
    SetVpnOn(String, bool),
    SetVpnConfig {
        vpn: String,
        managed: bool,
        connect_at_login: bool,
        reconnect: bool,
    },
    SetVpnTraffic(String, Traffic),
    SetNotifications(bool),
    SetTailscaleOn(bool),
    SwitchTailscale(String),
    ApplyConfig(ConfigDocument),
}

#[derive(Debug, Clone)]
pub struct Client {
    connection: Connection,
}

impl Client {
    /// Connects to the session bus. The daemon may still be missing.
    ///
    /// # Errors
    /// There is no session bus.
    pub async fn connect() -> Result<Self, ApiError> {
        // Switching a Tailscale profile is the slowest thing the daemon does.
        let builder = zbus::connection::Builder::session().method_timeout(Duration::from_secs(40));
        Ok(Self {
            connection: builder.build().await?,
        })
    }

    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    async fn call<B, R>(&self, method: &str, body: &B) -> Result<R, ApiError>
    where
        B: Serialize + DynamicType + Sync,
        R: DeserializeOwned,
    {
        let call =
            self.connection
                .call_method(Some(BUS_NAME), OBJECT, Some(INTERFACE), method, body);
        let reply = call.await?;
        let text: String = reply.body().deserialize()?;
        parse(&text)
    }

    /// With the e-mail addresses of Tailscale's accounts shortened.
    ///
    /// # Errors
    /// The daemon is not running.
    pub async fn status(&self) -> Result<Status, ApiError> {
        Ok(private(self.call("GetState", &()).await?))
    }

    /// What the daemon may do. A program elsewhere can get another answer.
    ///
    /// # Errors
    /// The daemon is not running.
    pub async fn permissions(&self) -> Result<Permissions, ApiError> {
        self.call("GetPermissions", &()).await
    }

    /// # Errors
    /// The destination is not valid, or the daemon is not running.
    pub async fn check(&self, destination: &str) -> Result<Check, ApiError> {
        self.call("Check", &destination).await
    }

    /// # Errors
    /// The daemon is not running.
    pub async fn history(&self) -> Result<History, ApiError> {
        let mut history: History = self.call("GetHistory", &()).await?;
        for change in &mut history.changes {
            change.detail = shorten_addresses(&change.detail);
        }
        Ok(history)
    }

    /// Forgets the latest changes. The changes themselves stay.
    ///
    /// # Errors
    /// The daemon is not running.
    pub async fn clear_history(&self) -> Result<History, ApiError> {
        self.call("ClearHistory", &()).await
    }

    /// # Errors
    /// The daemon is not running.
    pub async fn export(&self) -> Result<ConfigDocument, ApiError> {
        self.call("ExportConfig", &()).await
    }

    /// Asks for a change.
    ///
    /// # Errors
    /// The change was refused or failed. Nothing changed then.
    pub async fn change(&self, call: Call, options: Options) -> Result<Change, ApiError> {
        let origin = serde_json::to_value(options.origin).map_err(internal)?;
        let o: HashMap<&str, Variant> = HashMap::from([
            (
                "origin",
                Variant::from(origin.as_str().unwrap_or_default().to_owned()),
            ),
            ("dry-run", options.dry_run.into()),
            ("confirmed", options.confirmed.into()),
        ]);
        match call {
            Call::AddRule { target, vpn } => self.call("AddRule", &(target, vpn, o)).await,
            Call::RemoveRule(id) => self.call("RemoveRule", &(id, o)).await,
            Call::UndoRemove => self.call("UndoRemove", &(o,)).await,
            Call::SetRuleEnabled(id, on) => self.call("SetRuleEnabled", &(id, on, o)).await,
            Call::SetVpnOn(vpn, on) => self.call("SetVpnOn", &(vpn, on, o)).await,
            Call::SetVpnConfig {
                vpn,
                managed,
                connect_at_login,
                reconnect,
            } => {
                let body = (vpn, managed, connect_at_login, reconnect, o);
                self.call("SetVpnConfig", &body).await
            }
            Call::SetVpnTraffic(vpn, traffic) => {
                let all = traffic == Traffic::All;
                self.call("SetVpnAllTraffic", &(vpn, all, o)).await
            }
            Call::SetNotifications(on) => self.call("SetNotifications", &(on, o)).await,
            Call::SetTailscaleOn(on) => self.call("SetTailscaleOn", &(on, o)).await,
            Call::SwitchTailscale(id) => self.call("SwitchTailscale", &(id, o)).await,
            Call::ApplyConfig(document) => {
                let document = serde_json::to_string(&document).map_err(internal)?;
                self.call("ApplyConfig", &(document, o)).await
            }
        }
    }

    /// Finds a rule by its target, however it is written, or by its id.
    ///
    /// # Errors
    /// There is no such rule, or the daemon is not running.
    pub async fn find_rule(&self, text: &str) -> Result<u64, ApiError> {
        let status = self.status().await?;
        let target = text.parse::<Target>().map(|target| target.to_string()).ok();
        let mut rules = status.rules.iter();
        let found = rules.find(|r| Some(&r.target) == target.as_ref() || r.id.to_string() == text);
        let missing =
            || ApiError::new(ErrorCode::UnknownRule, format!("there is no rule {text:?}"));
        found.map(|rule| rule.id).ok_or_else(missing)
    }

    /// The change that sets only the given preferences of a VPN.
    ///
    /// # Errors
    /// There is no such VPN, or the daemon is not running.
    pub async fn configure_vpn(
        &self,
        vpn: String,
        managed: Option<bool>,
        connect_at_login: Option<bool>,
        reconnect: Option<bool>,
    ) -> Result<Call, ApiError> {
        let status = self.status().await?;
        let by_id = status.vpns.iter().find(|v| v.id == vpn);
        let now = by_id.or_else(|| {
            status
                .vpns
                .iter()
                .find(|v| v.name.eq_ignore_ascii_case(&vpn))
        });
        let missing = || ApiError::new(ErrorCode::UnknownVpn, format!("there is no VPN {vpn:?}"));
        let now = now.ok_or_else(missing)?;
        Ok(Call::SetVpnConfig {
            managed: managed.unwrap_or(now.managed),
            connect_at_login: connect_at_login.unwrap_or(now.connect_at_login),
            reconnect: reconnect.unwrap_or(now.reconnect),
            vpn,
        })
    }

    /// The change to a Tailscale profile given by its id or its label. The
    /// daemon refuses it if there is none.
    ///
    /// # Errors
    /// The daemon is not running.
    pub async fn switch_to(&self, profile: String) -> Result<Call, ApiError> {
        let status: Status = self.call("GetState", &()).await?;
        let profiles = status.tailscale.map_or_default(|t| t.profiles);
        let exact = profiles
            .iter()
            .find(|p| p.id == profile || p.label == profile);
        // As it is printed, if that is enough to tell which.
        let shown = || {
            let mut alike = profiles
                .iter()
                .filter(|p| shorten_addresses(&p.label) == profile);
            alike.next().filter(|_| alike.next().is_none())
        };
        let found = exact.or_else(shown).cloned();
        Ok(Call::SwitchTailscale(
            found.map_or(profile, |found| found.id),
        ))
    }

    /// Every new state of the daemon, as it happens.
    ///
    /// # Errors
    /// The bus refused the subscription.
    pub async fn changes(&self) -> Result<impl Stream<Item = Status> + use<>, ApiError> {
        let rule = MatchRule::builder()
            .msg_type(message::Type::Signal)
            .sender(BUS_NAME)
            .interface(INTERFACE)
            .member("StateChanged")
            .build()?;
        let signals = MessageStream::for_match_rule(rule, &self.connection, None).await?;
        Ok(signals.filter_map(|signal| async {
            let text: String = signal.ok()?.body().deserialize().ok()?;
            parse(&text).ok().map(private)
        }))
    }
}

fn private(mut status: Status) -> Status {
    let profiles = status
        .tailscale
        .iter_mut()
        .flat_map(|tailscale| &mut tailscale.profiles);
    for profile in profiles {
        profile.label = shorten_addresses(&profile.label);
    }
    status
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, ApiError> {
    serde_json::from_str(text).map_err(internal)
}

#[allow(clippy::needless_pass_by_value)] // Used as a function in `map_err`.
fn internal(error: serde_json::Error) -> ApiError {
    ApiError::new(
        ErrorCode::Internal,
        format!("the daemon speaks another version: {error}"),
    )
}
