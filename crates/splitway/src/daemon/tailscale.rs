//! Living beside Tailscale.
//!
//! Its command can take seconds or hang, so it always runs outside the engine.

use std::time::Duration;

use splitway_core::TailscaleNet;
use splitway_tailscale::{Tailscale, TsError, TsProfileId, TsState, TsStatus};
use tokio::time::Instant;
use tracing::warn;

use super::{
    Command, CommandError, Input, Outcome, Reply,
    commands::Note,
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

#[derive(Debug)]
pub(super) enum Action {
    SetUp(bool),
    Switch(TsProfileId),
}

impl Action {
    async fn run(self, tailscale: &dyn Tailscale) -> Result<(), TsError> {
        match self {
            Self::SetUp(on) => tailscale.set_up(on).await,
            Self::Switch(profile) => {
                let was_on = tailscale.status().await?.state != TsState::Stopped;
                tailscale.switch(&profile).await?;
                // Each profile remembers whether it was on, but someone who
                // changes while using it wants to go on using it.
                if was_on && tailscale.status().await?.state == TsState::Stopped {
                    tailscale.set_up(true).await?;
                }
                Ok(())
            }
        }
    }
}

/// An action that has ended, and who waits for it.
#[derive(Debug)]
pub(super) struct Finished {
    result: Result<(), TsError>,
    outcome: Outcome,
    note: Note,
    reply: Reply,
}

/// What a request comes to: the action, its name, what it is about and its risk.
type Planned = (Action, &'static str, String, Option<String>);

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
    fn ask_tailscale(&mut self, action: Option<(Action, Outcome, Note, Reply)>) {
        self.tailscale.poll_at = None;
        self.tailscale.turn += 1;
        let turn = self.tailscale.turn;
        let tailscale = self.outside.system.tailscale.clone();
        let input = self.out.input.clone();
        tokio::spawn(async move {
            let action = match action {
                Some((action, outcome, note, reply)) => {
                    let result = action.run(&*tailscale).await;
                    Some(Box::new(Finished {
                        result,
                        outcome,
                        note,
                        reply,
                    }))
                }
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
    pub(super) async fn start_tailscale(
        &mut self,
        action: Action,
        outcome: Outcome,
        note: Note,
        reply: Reply,
    ) {
        if let Some(status) = &mut self.tailscale.status {
            let turning_off = matches!(action, Action::SetUp(false));
            status.state = if turning_off {
                TsState::Stopping
            } else {
                TsState::Starting
            };
        }
        self.ask_tailscale(Some((action, outcome, note, reply)));
        self.apply().await;
    }

    /// Checks a request. `None` means there is nothing to do.
    pub(super) fn plan_tailscale(
        &self,
        command: &Command,
    ) -> Result<Option<Planned>, CommandError> {
        let absent = || CommandError::Tailscale(TsError::NotInstalled.to_string());
        let status = self.tailscale.status.as_ref().ok_or_else(absent)?;
        if !status.can_control {
            return Err(CommandError::TailscaleReadOnly);
        }
        match command {
            Command::SetTailscaleOn(on) => {
                let is_on = !matches!(status.state, TsState::Stopped | TsState::Stopping);
                if is_on == *on {
                    return Ok(None);
                }
                let (name, risk) = if *on {
                    ("tailscale-on", None)
                } else {
                    let risk = "turning Tailscale off cuts every connection that uses it";
                    ("tailscale-off", Some(risk.to_owned()))
                };
                Ok(Some((Action::SetUp(*on), name, String::new(), risk)))
            }
            Command::SwitchTailscale(id) => {
                if !status.can_switch {
                    return Err(CommandError::Tailscale(TsError::Format.to_string()));
                }
                let profile = status.profiles.iter().find(|profile| profile.id == *id);
                let profile = profile.ok_or(CommandError::UnknownProfile)?;
                if profile.active {
                    return Ok(None);
                }
                let risk = "changing profile cuts every connection of the current one";
                let detail = profile.label.clone();
                let action = Action::Switch(id.clone());
                Ok(Some((
                    action,
                    "tailscale-switch",
                    detail,
                    Some(risk.to_owned()),
                )))
            }
            _ => Ok(None),
        }
    }

    /// Names profiles that share everything else by their network, once seen.
    fn name_twins(&mut self, status: &mut TsStatus) {
        let tailnets = &mut self.state.tailnets;
        if let (Some(active), Some(tailnet)) = (status.active(), &status.tailnet) {
            tailnets.insert(active.id.clone(), tailnet.clone());
        }
        if status.can_switch {
            tailnets.retain(|id, _| status.profiles.iter().any(|profile| profile.id == *id));
        }
        for profile in &mut status.profiles {
            let (Some(name), Some(tailnet)) = (&profile.shared_label, tailnets.get(&profile.id))
            else {
                continue;
            };
            if tailnets.values().filter(|other| *other == tailnet).count() == 1 {
                profile.label = format!("{name} · {tailnet}");
            }
        }
    }

    pub(super) async fn tailscale_answered(
        &mut self,
        turn: u64,
        status: Result<TsStatus, TsError>,
        action: Option<Finished>,
    ) {
        if turn == self.tailscale.turn {
            let wait = match &status {
                Ok(status) if status.state == TsState::Starting => POLL_WHILE_STARTING,
                Err(TsError::NotInstalled) => POLL_WHEN_ABSENT,
                _ => POLL,
            };
            self.tailscale.poll_at = Some(Instant::now() + wait);
            let status = match status {
                Ok(mut status) => {
                    self.name_twins(&mut status);
                    Some(status)
                }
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
        if let Some(Finished {
            result,
            outcome,
            note,
            reply,
        }) = action
        {
            if result.is_ok() {
                self.record(note);
            }
            let failed = |error: TsError| CommandError::Tailscale(error.to_string());
            let _ = reply.send(result.map(|()| outcome).map_err(failed));
        }
    }
}
