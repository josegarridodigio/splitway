//! Living beside Tailscale.
//!
//! Its command can take seconds or hang, so it always runs outside the engine.

use std::time::Duration;

use splitway_core::TailscaleNet;
use splitway_tailscale::{TsError, TsProfileId, TsState, TsStatus};
use tokio::time::Instant;
use tracing::warn;

use super::{
    Command, CommandError, Input, Outcome, Reply,
    engine::{Engine, SETTLE},
};

const POLL: Duration = Duration::from_secs(15);
const POLL_WHILE_STARTING: Duration = Duration::from_secs(1);
/// How often to see whether it has been installed.
const POLL_WHEN_ABSENT: Duration = Duration::from_mins(1);

/// What the engine knows about Tailscale.
#[derive(Debug)]
pub(super) struct Watch {
    pub(super) status: Option<TsStatus>,
    /// Counts requests, to ignore the answers an action made out of date.
    turn: u64,
    /// When to ask again. `None` while an answer is on its way.
    pub(super) poll_at: Option<Instant>,
}

enum Action {
    SetUp(bool),
    Switch(TsProfileId),
}

impl Watch {
    pub(super) fn new() -> Self {
        Self {
            status: None,
            turn: 0,
            poll_at: Some(Instant::now()),
        }
    }

    /// Asks again soon, unless an answer is already on its way.
    pub(super) fn poll_soon(&mut self) {
        if let Some(at) = &mut self.poll_at {
            *at = (*at).min(Instant::now() + SETTLE);
        }
    }

    pub(super) fn net(&self) -> Option<TailscaleNet> {
        self.status.as_ref().map(|status| TailscaleNet {
            routes: status.routes.clone(),
            dns: status.dns_suffixes.clone(),
            exit_node: status.exit_node.clone(),
        })
    }
}

impl Engine {
    pub(super) fn poll_tailscale_due(&mut self) {
        if self
            .tailscale
            .poll_at
            .is_some_and(|at| at <= Instant::now())
        {
            self.ask_tailscale(None);
        }
    }

    /// Reads its state, after carrying out an action if there is one.
    fn ask_tailscale(&mut self, action: Option<(Action, Reply)>) {
        self.tailscale.poll_at = None;
        self.tailscale.turn += 1;
        let turn = self.tailscale.turn;
        let tailscale = self.outside.system.tailscale.clone();
        let input = self.out.input.clone();
        tokio::spawn(async move {
            let action = match action {
                Some((Action::SetUp(on), reply)) => Some((tailscale.set_up(on).await, reply)),
                Some((Action::Switch(id), reply)) => Some((tailscale.switch(&id).await, reply)),
                None => None,
            };
            let status = tailscale.status().await;
            if let Some(input) = input.upgrade() {
                let _ = input
                    .send(Input::Tailscale {
                        turn,
                        status,
                        action,
                    })
                    .await;
            }
        });
    }

    /// Starts an action. The answer to `reply` comes when it has finished.
    pub(super) async fn command_tailscale(&mut self, command: Command, reply: Reply) {
        let action = match self.plan_tailscale(command) {
            Ok(Some(action)) => action,
            Ok(None) => {
                let _ = reply.send(Ok(Outcome::default()));
                return;
            }
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        if !matches!(action, Action::SetUp(false))
            && let Some(status) = &mut self.tailscale.status
        {
            status.state = TsState::Starting;
        }
        self.ask_tailscale(Some((action, reply)));
        self.apply().await;
    }

    /// Checks a request. `None` means there is nothing to do.
    fn plan_tailscale(&self, command: Command) -> Result<Option<Action>, CommandError> {
        let absent = || CommandError::Tailscale(TsError::NotInstalled.to_string());
        let status = self.tailscale.status.as_ref().ok_or_else(absent)?;
        if !status.can_control {
            return Err(CommandError::TailscaleReadOnly);
        }
        match command {
            Command::SetTailscaleOn(on) => {
                let is_on = status.state != TsState::Stopped;
                Ok((is_on != on).then_some(Action::SetUp(on)))
            }
            Command::SwitchTailscale(id) => {
                if !status.can_switch {
                    return Err(CommandError::Tailscale(TsError::Format.to_string()));
                }
                let profile = status.profiles.iter().find(|profile| profile.id == id);
                let profile = profile.ok_or(CommandError::UnknownProfile)?;
                Ok((!profile.active).then_some(Action::Switch(id)))
            }
            _ => Ok(None),
        }
    }

    pub(super) async fn tailscale_answered(
        &mut self,
        turn: u64,
        status: Result<TsStatus, TsError>,
        action: Option<(Result<(), TsError>, Reply)>,
    ) {
        if turn == self.tailscale.turn {
            let wait = match &status {
                Ok(status) if status.state == TsState::Starting => POLL_WHILE_STARTING,
                Err(TsError::NotInstalled) => POLL_WHEN_ABSENT,
                _ => POLL,
            };
            self.tailscale.poll_at = Some(Instant::now() + wait);
            let status = match status {
                Ok(status) => Some(status),
                Err(TsError::NotInstalled) => None,
                Err(error) => {
                    // What was known is better than nothing.
                    warn!(%error, "the state of Tailscale could not be read");
                    self.tailscale.status.clone()
                }
            };
            if status != self.tailscale.status {
                self.tailscale.status = status;
                self.apply().await;
            }
        }
        if let Some((result, reply)) = action {
            let changed = Outcome {
                changed: true,
                ..Outcome::default()
            };
            let _ = reply.send(
                result
                    .map(|()| changed)
                    .map_err(|e| CommandError::Tailscale(e.to_string())),
            );
        }
    }
}
