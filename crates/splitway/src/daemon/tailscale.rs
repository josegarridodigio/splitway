//! Living beside Tailscale, and turning it on for the rules that use it.
//!
//! Its command can take seconds or hang, so it always runs outside the engine.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use splitway_api::{Cause, Origin};
use splitway_core::{Rule, RuleId, TailscaleNet, Target};
use splitway_tailscale::{Tailscale, TsError, TsProfileId, TsState, TsStatus};
use tokio::{sync::oneshot, time::Instant};
use tracing::warn;

use super::{
    Command, CommandError, Input, Notice, Outcome, Reply, RuleState, TAILSCALE_INTERFACE,
    commands::Note,
    engine::{Engine, SETTLE},
    policy::TsDns,
};

const POLL: Duration = Duration::from_secs(15);
const POLL_WHILE_STARTING: Duration = Duration::from_secs(1);
/// How often to see whether it has been installed.
const POLL_WHEN_ABSENT: Duration = Duration::from_mins(1);
/// How often to look for a route that a program waits for.
const LOOK: Duration = Duration::from_millis(100);
/// Tailscale says it is running before it knows the devices of the network.
const SETTLING: Duration = Duration::from_secs(20);
/// Someone who turns Tailscale off does not want it back at once.
const QUIET: Duration = Duration::from_mins(5);
/// How often to say that an account is needed. Programs ask again and again.
const REMIND: Duration = Duration::from_mins(5);

/// What the engine knows about Tailscale.
#[derive(Debug)]
pub(super) struct Watch {
    pub(super) status: Option<TsStatus>,
    /// Counts requests, to ignore the answers an action made out of date.
    turn: u64,
    /// When to ask again. `None` while an answer is on its way.
    pub(super) poll_at: Option<Instant>,
    /// When to look at its routes again.
    pub(super) look_at: Option<Instant>,
    /// The profile in use, and since when.
    running: Option<(TsProfileId, Instant)>,
    /// The profile being connected.
    connecting: Option<Connecting>,
    /// When it was last turned off.
    off_at: Option<Instant>,
    /// When the user was last told that a profile is needed.
    told: BTreeMap<TsProfileId, Instant>,
    waiting: Vec<Waiting>,
    /// Whether a rule lacked its route the last time.
    awaiting: bool,
}

#[derive(Debug)]
struct Connecting {
    profile: TsProfileId,
    /// The destination that asked for it. `None` if the user did.
    destination: Option<String>,
}

/// A DNS answer that waits for Tailscale.
#[derive(Debug)]
struct Waiting {
    profile: TsProfileId,
    /// The addresses it needs a route to. Empty if it only needs the profile.
    addresses: Vec<IpAddr>,
    done: oneshot::Sender<()>,
}

#[derive(Debug)]
pub(super) enum Action {
    SetUp(bool),
    Switch(TsProfileId),
    Connect {
        profile: TsProfileId,
        /// Even if another profile is in use.
        force: bool,
    },
}

impl Action {
    async fn run(self, tailscale: &dyn Tailscale) -> Result<(), TsError> {
        match self {
            Self::SetUp(on) => tailscale.set_up(on).await,
            Self::Switch(profile) => {
                let off = tailscale.status().await?.state == TsState::Stopped;
                if off {
                    tailscale.switch(&profile).await
                } else {
                    // Each profile remembers whether it was on.
                    connect(tailscale, &profile, true).await
                }
            }
            Self::Connect { profile, force } => connect(tailscale, &profile, force).await,
        }
    }
}

async fn connect(
    tailscale: &dyn Tailscale,
    profile: &TsProfileId,
    force: bool,
) -> Result<(), TsError> {
    // Asked again here: someone may have connected another profile just now.
    let now = tailscale.status().await?;
    if now.active().is_none_or(|active| active.id != *profile) {
        if now.state != TsState::Stopped && !force {
            return Err(TsError::InUse);
        }
        tailscale.switch(profile).await?;
    }
    match tailscale.status().await?.state {
        TsState::Running | TsState::Starting => Ok(()),
        TsState::NeedsLogin => Err(TsError::NeedsLogin),
        TsState::Stopped | TsState::Stopping => tailscale.set_up(true).await,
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
            look_at: None,
            running: None,
            connecting: None,
            off_at: None,
            told: BTreeMap::new(),
            waiting: Vec::new(),
            awaiting: false,
        }
    }

    /// Asks again soon, unless an answer is already on its way.
    pub(super) fn poll_soon(&mut self) {
        if let Some(at) = &mut self.poll_at {
            *at = (*at).min(Instant::now() + SETTLE);
        }
    }

    /// What it resolves by itself, for the profile in use.
    pub(super) fn dns(&self) -> Option<TsDns> {
        let (profile, _) = self.running.clone()?;
        let suffixes = self.status.as_ref()?.dns_suffixes.clone();
        Some(TsDns { profile, suffixes })
    }

    /// Whether this profile is in use but may not know its network yet.
    fn is_settling(&self, profile: &TsProfileId) -> bool {
        let running = self
            .running
            .as_ref()
            .filter(|(current, _)| current == profile);
        running.is_some_and(|(_, since)| since.elapsed() < SETTLING)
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
        if let Action::Connect {
            profile,
            force: true,
        } = &action
        {
            let profile = profile.clone();
            self.tailscale.connecting = Some(Connecting {
                profile,
                destination: None,
            });
        }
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
            Command::ConnectTailscale(id) => {
                let profile = status.profile(id).ok_or(CommandError::UnknownProfile)?;
                if status.uses(id) {
                    return Ok(None);
                }
                if !profile.active && !status.can_switch {
                    return Err(CommandError::Tailscale(TsError::Format.to_string()));
                }
                let cuts = !profile.active && status.state != TsState::Stopped;
                let risk = "changing profile cuts every connection of the current one";
                let action = Action::Connect {
                    profile: id.clone(),
                    force: true,
                };
                let risk = cuts.then(|| risk.to_owned());
                Ok(Some((
                    action,
                    "tailscale-connect",
                    profile.label.clone(),
                    risk,
                )))
            }
            _ => Ok(None),
        }
    }

    /// A program asked for a name of a rule that uses Tailscale. Dropping
    /// `done` lets the answer go on.
    pub(super) async fn tailscale_wanted(&mut self, rule: RuleId, done: oneshot::Sender<()>) {
        if self.suspended || self.physical.is_none() {
            return;
        }
        let Some(rule) = self.config.rules.enabled(rule) else {
            return;
        };
        let Some(id) = rule.via.tailscale().cloned() else {
            return;
        };
        let destination = rule.target.to_string();
        let connecting = self.tailscale.connecting.as_ref();
        if connecting.is_some_and(|connecting| connecting.profile == id) {
            return self.wait_for_tailscale(id, vec![], done);
        }
        let idle = connecting.is_none();
        let Some(status) = &self.tailscale.status else {
            return;
        };
        let Some(profile) = status.profile(&id) else {
            return;
        };
        match status.state {
            TsState::Running | TsState::NeedsLogin if profile.active => {}
            TsState::Starting if profile.active => self.wait_for_tailscale(id, vec![], done),
            TsState::Stopped | TsState::Stopping => {
                let allowed = status.can_control && (profile.active || status.can_switch);
                let off_at = self.tailscale.off_at;
                let quiet = off_at.is_some_and(|at| at.elapsed() < QUIET);
                if !allowed || quiet || !idle || !self.config.tailscale_on_demand {
                    return self.say_needed(&id, destination);
                }
                let note = Note {
                    origin: Origin::OnDemand,
                    action: "tailscale-connect",
                    detail: profile.label.clone(),
                };
                let destination = Some(destination);
                self.tailscale.connecting = Some(Connecting {
                    profile: id.clone(),
                    destination,
                });
                self.wait_for_tailscale(id.clone(), vec![], done);
                let action = Action::Connect {
                    profile: id,
                    force: false,
                };
                // Nobody waits for the outcome: it is told with a notice.
                let (reply, _) = oneshot::channel();
                self.start_tailscale(action, Outcome::default(), note, reply)
                    .await;
            }
            _ => self.say_needed(&id, destination),
        }
    }

    /// Tells the user that a destination needs another account, now and then.
    fn say_needed(&mut self, id: &TsProfileId, destination: String) {
        let told = self.tailscale.told.get(id);
        if told.is_some_and(|at| at.elapsed() < REMIND) {
            return;
        }
        let Some(status) = &self.tailscale.status else {
            return;
        };
        let label = |id: &TsProfileId| status.profile(id).map(|profile| profile.label.clone());
        let off = matches!(status.state, TsState::Stopped | TsState::Stopping);
        let active = status.active().filter(|active| !off && active.id != *id);
        let notice = Notice::TailscaleNeeded {
            account: label(id).unwrap_or_else(|| id.0.clone()),
            profile: id.clone(),
            destination,
            in_use: active.map(|active| active.label.clone()),
        };
        self.tailscale.told.insert(id.clone(), Instant::now());
        self.notify(notice);
    }

    /// Lets an answer go once Tailscale can carry it.
    pub(super) fn wait_for_tailscale(
        &mut self,
        profile: TsProfileId,
        addresses: Vec<IpAddr>,
        done: oneshot::Sender<()>,
    ) {
        self.tailscale.waiting.push(Waiting {
            profile,
            addresses,
            done,
        });
        self.release_waiting();
        self.plan_look();
    }

    fn release_waiting(&mut self) {
        let waiting = std::mem::take(&mut self.tailscale.waiting);
        let (still, ready) = waiting
            .into_iter()
            .filter(|one| !one.done.is_closed())
            .partition::<Vec<_>, _>(|one| self.must_wait(one));
        self.tailscale.waiting = still;
        for one in ready {
            let _ = one.done.send(());
        }
    }

    fn must_wait(&self, one: &Waiting) -> bool {
        let connecting = self.tailscale.connecting.as_ref();
        if connecting.is_some_and(|connecting| connecting.profile == one.profile) {
            return true;
        }
        let Some(status) = &self.tailscale.status else {
            return false;
        };
        let starting = status.state == TsState::Starting;
        if starting
            && status
                .active()
                .is_some_and(|active| active.id == one.profile)
        {
            return true;
        }
        self.tailscale.is_settling(&one.profile)
            && one.addresses.iter().any(|ip| !self.is_via_tailscale(*ip))
    }

    fn is_via_tailscale(&self, ip: IpAddr) -> bool {
        let interface = self.outside.system.kernel.route_interface(ip);
        interface.is_ok_and(|interface| interface == TAILSCALE_INTERFACE)
    }

    /// The addresses of a rule that should use Tailscale now and do not.
    fn out_of_reach(&self, rule: &Rule) -> Option<IpAddr> {
        self.tailscale_addresses(rule)
            .into_iter()
            .find(|ip| !self.is_via_tailscale(*ip))
    }

    fn tailscale_addresses(&self, rule: &Rule) -> Vec<IpAddr> {
        match &rule.target {
            Target::Net(net) => vec![net.addr()],
            _ => self.state.learned.addresses(rule.id).collect(),
        }
    }

    /// Whether a rule of the profile in use does not work yet.
    fn awaits_routes(&self) -> bool {
        let Some((profile, _)) = &self.tailscale.running else {
            return false;
        };
        let mut rules = self.config.rules.iter();
        rules.any(|rule| {
            rule.enabled
                && rule.via.tailscale() == Some(profile)
                && self.out_of_reach(rule).is_some()
        })
    }

    fn plan_look(&mut self) {
        let settling = self.tailscale.running.as_ref().is_some_and(|(_, since)| {
            // Once more after that, to say that it does not work.
            since.elapsed() < SETTLING + 2 * POLL_WHILE_STARTING
        });
        self.tailscale.awaiting = self.awaits_routes();
        let wait = if !self.tailscale.waiting.is_empty() {
            Some(LOOK)
        } else if settling && self.tailscale.awaiting {
            Some(POLL_WHILE_STARTING)
        } else {
            None
        };
        self.tailscale.look_at = wait.map(|wait| Instant::now() + wait);
    }

    /// Nothing announces a new route of Tailscale, so it has to be looked for.
    pub(super) async fn look_at_tailscale(&mut self) {
        self.release_waiting();
        self.apply().await;
        self.plan_look();
    }

    pub(super) fn tailscale_rule_state(
        &self,
        rule: &Rule,
        id: &TsProfileId,
    ) -> (RuleState, Option<Cause>) {
        let Some(status) = &self.tailscale.status else {
            return (RuleState::Error, Some(Cause::TailscaleMissing));
        };
        let connecting = self.tailscale.connecting.as_ref();
        if connecting.is_some_and(|connecting| connecting.profile == *id) {
            return (RuleState::Pending, None);
        }
        let Some(profile) = status.profile(id) else {
            // Without the list there is no telling.
            return if status.can_switch {
                (RuleState::Error, Some(Cause::ProfileMissing))
            } else {
                (RuleState::Pending, None)
            };
        };
        match (status.state, status.active()) {
            (TsState::Stopped | TsState::Stopping, _) => {
                return (RuleState::Standby, Some(Cause::TailscaleOff));
            }
            (_, Some(active)) if active.id != *id => {
                let (wanted, in_use) = (profile.label.clone(), active.label.clone());
                return (
                    RuleState::Standby,
                    Some(Cause::OtherAccount { wanted, in_use }),
                );
            }
            (TsState::NeedsLogin, _) => {
                return (RuleState::Standby, Some(Cause::TailscaleLogin));
            }
            (TsState::Starting, _) => return (RuleState::Pending, None),
            (TsState::Running, _) => {}
        }
        if self.tailscale_addresses(rule).is_empty() {
            return (RuleState::Pending, None);
        }
        match self.out_of_reach(rule) {
            None => (RuleState::ViaTailscale, None),
            Some(_) if self.tailscale.is_settling(id) => (RuleState::Pending, None),
            Some(address) => (RuleState::Error, Some(Cause::OutOfReach { address })),
        }
    }

    /// Remembers what is seen of a status, and names twins by their network.
    fn digest(&mut self, status: &mut TsStatus) {
        if let (Some(active), Some(tailnet)) = (status.active(), &status.tailnet) {
            self.state
                .tailnets
                .insert(active.id.clone(), tailnet.clone());
        }
        if status.can_switch {
            let gone = |id: &TsProfileId| status.profiles.iter().all(|profile| profile.id != *id);
            self.state.tailnets.retain(|id, _| !gone(id));
        }
        let tailnets = &self.state.tailnets;
        for profile in &mut status.profiles {
            let (Some(name), Some(tailnet)) = (&profile.shared_label, tailnets.get(&profile.id))
            else {
                continue;
            };
            if tailnets.values().filter(|other| *other == tailnet).count() == 1 {
                profile.label = format!("{name} · {tailnet}");
            }
        }
        let now = Instant::now();
        let active = status.active().map(|active| active.id.clone());
        match (status.state, active) {
            (TsState::Running, Some(id)) => {
                if self
                    .tailscale
                    .running
                    .as_ref()
                    .is_none_or(|(current, _)| *current != id)
                {
                    self.tailscale.told.remove(&id);
                    self.tailscale.running = Some((id, now));
                }
                self.tailscale.off_at = None;
            }
            (TsState::Starting, _) => self.tailscale.running = None,
            _ => {
                if self.tailscale.running.take().is_some() {
                    self.tailscale.off_at = Some(now);
                }
            }
        }
    }

    pub(super) async fn tailscale_answered(
        &mut self,
        turn: u64,
        status: Result<TsStatus, TsError>,
        action: Option<Finished>,
    ) {
        let mut connected = None;
        if turn == self.tailscale.turn {
            let wait = match &status {
                Ok(status) if status.state == TsState::Starting => POLL_WHILE_STARTING,
                Err(TsError::NotInstalled) => POLL_WHEN_ABSENT,
                _ => POLL,
            };
            self.tailscale.poll_at = Some(Instant::now() + wait);
            if let Some(Finished { .. }) = &action {
                connected = self.tailscale.connecting.take();
            }
            let status = match status {
                Ok(mut status) => {
                    self.digest(&mut status);
                    Some(status)
                }
                Err(TsError::NotInstalled) => {
                    self.tailscale.running = None;
                    None
                }
                Err(error) => {
                    // What was known is better than nothing.
                    warn!(%error, "the state of Tailscale could not be read");
                    self.tailscale.status.clone()
                }
            };
            let looking = self.tailscale.awaiting || self.awaits_routes();
            if status != self.tailscale.status || connected.is_some() || looking {
                self.tailscale.status = status;
                self.apply().await;
            }
            self.release_waiting();
            self.plan_look();
        }
        if let Some(Finished {
            result,
            outcome,
            note,
            reply,
        }) = action
        {
            if let Some(Connecting {
                profile,
                destination: Some(destination),
            }) = connected
            {
                if result.is_ok() {
                    let account = note.detail.clone();
                    self.notify(Notice::TailscaleOn {
                        account,
                        destination,
                    });
                } else {
                    warn!(?result, "Tailscale could not be turned on");
                    self.say_needed(&profile, destination);
                }
            }
            if result.is_ok() {
                self.record(note);
            }
            let failed = |error: TsError| CommandError::Tailscale(error.to_string());
            let _ = reply.send(result.map(|()| outcome).map_err(failed));
        }
    }
}
