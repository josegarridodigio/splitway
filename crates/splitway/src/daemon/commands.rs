//! Changes the user asks for.
//!
//! Every request is first planned, which checks it and changes nothing, and
//! then carried out. A rehearsal stops after the plan, and so does a risky
//! request that nobody confirmed.

use std::time::{Duration, SystemTime};

use splitway_api::{Activity, Origin};
use splitway_core::{Config, Rule, RuleError, RuleId, Target, Traffic, VpnConfig, VpnId};
use splitway_nm::{NmError, SavedProfile, VpnState};
use tracing::warn;

use super::{
    Command, CommandError, Notice, Outcome, Reply, Request, engine::Engine, tailscale::Action,
    vpn::Vpn,
};

const MAX_HISTORY: usize = 50;
const HISTORY_AGE: Duration = Duration::from_hours(30 * 24);

/// What carrying out a request takes.
pub(super) enum Effect {
    Configure {
        config: Box<Config>,
        removed: Removed,
        /// Rules whose names should be resolved right away.
        resolve: Vec<RuleId>,
    },
    TurnVpn(VpnId, bool),
    Tailscale(Action),
}

/// What happens to the rule that can be brought back.
pub(super) enum Removed {
    Keep,
    Replace(usize, Rule),
    Clear,
}

/// Who did what, for the history.
#[derive(Debug)]
pub(super) struct Note {
    origin: Origin,
    action: &'static str,
    detail: String,
}

struct Plan {
    outcome: Outcome,
    /// `None` when things are already as asked.
    effect: Option<Effect>,
    action: &'static str,
    detail: String,
}

impl Plan {
    fn nothing(rule: Option<RuleId>) -> Self {
        let outcome = Outcome {
            rule,
            ..Outcome::default()
        };
        Self {
            outcome,
            effect: None,
            action: "",
            detail: String::new(),
        }
    }

    fn new(effect: Effect, action: &'static str, detail: impl Into<String>) -> Self {
        let outcome = Outcome {
            changed: true,
            ..Outcome::default()
        };
        Self {
            outcome,
            effect: Some(effect),
            action,
            detail: detail.into(),
        }
    }

    fn about(mut self, rule: RuleId) -> Self {
        self.outcome.rule = Some(rule);
        self
    }

    fn risking(mut self, risk: Option<String>) -> Self {
        self.outcome.risk = risk;
        self
    }
}

impl Engine {
    pub(super) async fn execute(&mut self, request: Request, reply: Reply) {
        let Request {
            command,
            origin,
            dry_run,
            confirmed,
        } = request;
        let Plan {
            mut outcome,
            effect,
            action,
            detail,
        } = match self.plan_command(command) {
            Ok(plan) => plan,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        outcome.dry_run = dry_run;
        let effect = match effect {
            Some(effect) if !dry_run => effect,
            _ => {
                let _ = reply.send(Ok(outcome));
                return;
            }
        };
        if let (Some(risk), false) = (&outcome.risk, confirmed) {
            let _ = reply.send(Err(CommandError::NeedsConfirmation(risk.clone())));
            return;
        }
        let note = Note {
            origin,
            action,
            detail,
        };
        let done = match effect {
            Effect::Tailscale(action) => {
                // It answers by itself, because it can take long.
                return self.start_tailscale(action, outcome, note, reply).await;
            }
            Effect::Configure {
                config,
                removed,
                resolve,
            } => self.configure(*config, removed, &resolve).await,
            Effect::TurnVpn(id, on) => self.turn_vpn(&id, on).await,
        };
        if done.is_ok() {
            self.record(note);
            self.sync().await;
        }
        let _ = reply.send(done.map(|()| outcome));
    }

    pub(super) fn record(&mut self, note: Note) {
        let Note {
            origin,
            action,
            detail,
        } = note;
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let at = since.map_or(0, |since| since.as_secs());
        let action = action.to_owned();
        self.state.history.insert(
            0,
            Activity {
                at,
                origin,
                action,
                detail,
            },
        );
        self.state.history.truncate(MAX_HISTORY);
        self.forget_old_changes();
        self.store();
    }

    /// Saved with the next change of state.
    pub(super) fn forget_old_changes(&mut self) {
        let oldest = SystemTime::now() - HISTORY_AGE;
        let oldest = oldest
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |age| age.as_secs());
        self.state.history.retain(|change| change.at >= oldest);
    }

    // Planning

    fn plan_command(&self, command: Command) -> Result<Plan, CommandError> {
        match command {
            Command::AddRule { target, vpn } => self.plan_add(&target, &vpn),
            Command::RemoveRule(id) => {
                let mut config = self.config.clone();
                let (index, rule) = config.rules.remove(id).ok_or(CommandError::UnknownRule)?;
                let detail = self.describe(&rule);
                let effect = Effect::Configure {
                    config: config.into(),
                    removed: Removed::Replace(index, rule),
                    resolve: vec![],
                };
                Ok(Plan::new(effect, "rule-remove", detail).about(id))
            }
            Command::UndoRemove => self.plan_undo(),
            Command::SetRuleEnabled(id, enabled) => {
                let rule = self.config.rules.iter().find(|rule| rule.id == id);
                let rule = rule.ok_or(CommandError::UnknownRule)?;
                if rule.enabled == enabled {
                    return Ok(Plan::nothing(Some(id)));
                }
                let detail = self.describe(rule);
                let mut config = self.config.clone();
                config.rules.set_enabled(id, enabled);
                let effect = Effect::Configure {
                    config: config.into(),
                    removed: Removed::Keep,
                    resolve: vec![id],
                };
                let action = if enabled {
                    "rule-enable"
                } else {
                    "rule-disable"
                };
                Ok(Plan::new(effect, action, detail).about(id))
            }
            Command::SetVpnOn(id, on) => {
                let vpn = self.vpns.get(&id).ok_or(CommandError::UnknownVpn)?;
                let is_on = vpn.state != VpnState::Down;
                if is_on == on && (on || !vpn.wanted) {
                    return Ok(Plan::nothing(None));
                }
                let (action, risk) = if on {
                    (
                        "vpn-on",
                        format!("connecting {} can interrupt open connections", vpn.name),
                    )
                } else {
                    (
                        "vpn-off",
                        format!("without {} its destinations go out directly", vpn.name),
                    )
                };
                let plan = Plan::new(Effect::TurnVpn(id, on), action, vpn.name.clone());
                Ok(plan.risking(Some(risk)))
            }
            Command::SetVpnConfig(id, to) => {
                let vpn = self.vpns.get(&id).ok_or(CommandError::UnknownVpn)?;
                let detail = vpn.name.clone();
                let mut config = self.config.clone();
                config.vpns.insert(id, to);
                self.refuse_unroutable(&config)?;
                Ok(self.plan_config(config, "vpn-set", detail))
            }
            Command::SetVpnTraffic(id, traffic) => self.plan_traffic(&id, traffic),
            Command::SetNotifications(notifications) => {
                let action = if notifications {
                    "notifications-on"
                } else {
                    "notifications-off"
                };
                let config = Config {
                    notifications,
                    ..self.config.clone()
                };
                Ok(self.plan_config(config, action, ""))
            }
            Command::ApplyConfig {
                rules,
                vpns,
                notifications,
            } => self.plan_document(&rules, vpns, notifications),
            Command::SetTailscaleOn(_) | Command::SwitchTailscale(_) => {
                let Some((action, name, detail, risk)) = self.plan_tailscale(&command)? else {
                    return Ok(Plan::nothing(None));
                };
                Ok(Plan::new(Effect::Tailscale(action), name, detail).risking(risk))
            }
        }
    }

    fn plan_undo(&self) -> Result<Plan, CommandError> {
        let (index, rule) = self.removed.clone().ok_or(CommandError::NothingToUndo)?;
        if self.config.rules.iter().any(|r| r.target == rule.target) {
            return Err(CommandError::Duplicate(rule.target.to_string()));
        }
        let (id, detail) = (rule.id, self.describe(&rule));
        let mut config = self.config.clone();
        config.rules.restore(index, rule);
        let effect = Effect::Configure {
            config: config.into(),
            removed: Removed::Clear,
            resolve: vec![id],
        };
        Ok(Plan::new(effect, "rule-undo", detail).about(id))
    }

    fn plan_traffic(&self, id: &VpnId, traffic: Traffic) -> Result<Plan, CommandError> {
        let vpn = self.vpns.get(id).ok_or(CommandError::UnknownVpn)?;
        if !vpn.config.managed {
            return Err(CommandError::NotManaged);
        }
        let action = match traffic {
            Traffic::All => "traffic-all",
            Traffic::Chosen => "traffic-chosen",
        };
        Ok(self.plan_config(self.with_traffic(id, traffic), action, vpn.name.clone()))
    }

    /// The configuration with this traffic for a VPN. Only one carries it all.
    fn with_traffic(&self, id: &VpnId, traffic: Traffic) -> Config {
        let mut config = self.config.clone();
        if traffic == Traffic::All {
            for other in config.vpns.values_mut() {
                other.traffic = Traffic::Chosen;
            }
        }
        config.vpns.entry(id.clone()).or_default().traffic = traffic;
        config
    }

    /// Someone connected a VPN from the system's menu, where it means "use it
    /// for everything".
    pub(super) fn give_all_traffic(&mut self, id: &VpnId) {
        let config = self.with_traffic(id, Traffic::All);
        if self.same_config(&config) {
            return;
        }
        if let Err(error) = config.save(&self.paths.config) {
            warn!(%error, "the change of traffic will not be remembered");
        }
        self.config = config;
        for (id, vpn) in &mut self.vpns {
            vpn.config = self.config.vpns.get(id).copied().unwrap_or_default();
        }
        let name = self.vpns.get(id).map_or_default(|vpn| vpn.name.clone());
        self.record(Note {
            origin: Origin::System,
            action: "traffic-all",
            detail: name.clone(),
        });
        self.notify(Notice::AllTraffic(name));
    }

    fn describe(&self, rule: &Rule) -> String {
        let vpn = self
            .vpns
            .get(&rule.vpn)
            .map_or(&rule.vpn.0, |vpn| &vpn.name);
        format!("{} → {vpn}", rule.target)
    }

    fn plan_add(&self, target: &str, vpn: &VpnId) -> Result<Plan, CommandError> {
        if !self.vpns.contains_key(vpn) {
            return Err(CommandError::UnknownVpn);
        }
        let target: Target = target.parse().map_err(|e| refuse(target, &e))?;
        let mut config = self.config.clone();
        let name = target.to_string();
        match config.rules.add(target, vpn.clone(), &self.local()) {
            Ok((id, warnings)) => {
                let rule = config.rules.iter().find(|rule| rule.id == id);
                let detail = rule.map_or_default(|rule| self.describe(rule));
                let effect = Effect::Configure {
                    config: config.into(),
                    removed: Removed::Keep,
                    resolve: vec![id],
                };
                let mut plan = Plan::new(effect, "rule-add", detail).about(id);
                plan.outcome.warnings = warnings;
                Ok(plan)
            }
            Err(RuleError::Duplicate(id))
                if config
                    .rules
                    .iter()
                    .any(|rule| rule.id == id && rule.vpn == *vpn) =>
            {
                Ok(Plan::nothing(Some(id)))
            }
            Err(error) => Err(refuse(&name, &error)),
        }
    }

    fn plan_document(
        &self,
        rules: &[(String, VpnId, bool)],
        vpns: Vec<(VpnId, VpnConfig)>,
        notifications: bool,
    ) -> Result<Plan, CommandError> {
        let mentioned = rules
            .iter()
            .map(|(_, vpn, _)| vpn)
            .chain(vpns.iter().map(|(id, _)| id));
        if mentioned.into_iter().any(|id| !self.vpns.contains_key(id)) {
            return Err(CommandError::UnknownVpn);
        }
        let mut parsed = Vec::with_capacity(rules.len());
        for (text, vpn, enabled) in rules {
            let target: Target = text.parse().map_err(|e| refuse(text, &e))?;
            parsed.push((target, vpn.clone(), *enabled));
        }
        let replaced = self.config.rules.replaced(parsed, &self.local());
        let (rules, warnings) = replaced.map_err(|(target, e)| refuse(&target.to_string(), &e))?;
        let all = vpns
            .iter()
            .filter(|(_, vpn)| vpn.traffic == Traffic::All)
            .count();
        if all > 1 {
            let reason = "only one VPN can carry all traffic";
            return Err(CommandError::Invalid(reason.to_owned()));
        }
        let config = Config {
            rules,
            vpns: vpns.into_iter().collect(),
            notifications,
        };
        self.refuse_unroutable(&config)?;
        let mut plan = self.plan_config(config, "config-apply", "");
        plan.outcome.warnings = warnings;
        Ok(plan)
    }

    /// Plans a configuration as a whole. Rules that are new get resolved.
    fn plan_config(&self, config: Config, action: &'static str, detail: impl Into<String>) -> Plan {
        if self.same_config(&config) {
            return Plan::nothing(None);
        }
        let known = |id: RuleId| self.config.rules.iter().any(|rule| rule.id == id);
        let resolve = config
            .rules
            .iter()
            .map(|rule| rule.id)
            .filter(|id| !known(*id))
            .collect();
        let risk = self.risk_of(&config);
        let effect = Effect::Configure {
            config: config.into(),
            removed: Removed::Keep,
            resolve,
        };
        Plan::new(effect, action, detail).risking(risk)
    }

    /// Refuses to begin managing a VPN over PPP. Its routes cannot be changed,
    /// so managing it would only take its default route away.
    fn refuse_unroutable(&self, config: &Config) -> Result<(), CommandError> {
        let begins = |(id, vpn): &(&VpnId, &Vpn)| {
            !vpn.routable
                && !vpn.config.managed
                && config.vpns.get(*id).is_some_and(|to| to.managed)
        };
        match self.vpns.iter().find(begins) {
            Some((_, vpn)) => Err(CommandError::Unsupported(vpn.name.clone())),
            None => Ok(()),
        }
    }

    /// How this configuration can cut connectivity, if it can.
    fn risk_of(&self, config: &Config) -> Option<String> {
        let to = |id: &VpnId| config.vpns.get(id).copied().unwrap_or_default();
        let changed = self
            .vpns
            .iter()
            .filter(|(id, vpn)| to(id).managed != vpn.config.managed);
        let names: Vec<&str> = changed.map(|(_, vpn)| vpn.name.as_str()).collect();
        let mut risks = Vec::new();
        if !names.is_empty() {
            let names = names.join(", ");
            risks.push(format!(
                "it changes the profile of {names}, and reconnects it if it is on"
            ));
        }
        let moves = |(id, vpn): (&VpnId, &Vpn)| {
            let to = to(id);
            to.managed && to.traffic != vpn.config.traffic && vpn.tunnel().is_some()
        };
        if self.vpns.iter().any(moves) {
            risks.push("it can interrupt every open connection".to_owned());
        }
        (!risks.is_empty()).then(|| risks.join("; "))
    }

    /// A VPN that is not mentioned is the same as one with default settings.
    fn same_config(&self, other: &Config) -> bool {
        let same_vpns = self.config.vpns.keys().chain(other.vpns.keys()).all(|id| {
            let of = |config: &Config| config.vpns.get(id).copied().unwrap_or_default();
            of(&self.config) == of(other)
        });
        same_vpns
            && self.config.rules == other.rules
            && self.config.notifications == other.notifications
    }

    // Carrying out

    /// Replaces the configuration, or changes nothing.
    async fn configure(
        &mut self,
        config: Config,
        removed: Removed,
        resolve: &[RuleId],
    ) -> Result<(), CommandError> {
        let mut done: Vec<(VpnId, SavedProfile)> = Vec::new();
        let changes: Vec<(VpnId, bool)> = self
            .vpns
            .iter()
            .map(|(id, vpn)| (id, vpn, config.vpns.get(id).is_some_and(|to| to.managed)))
            .filter(|(_, vpn, managed)| vpn.config.managed != *managed)
            .map(|(id, _, managed)| (id.clone(), managed))
            .collect();
        let network = self.outside.system.network.clone();
        let original = self.state.saved.clone();
        let mut failure = None;
        for (id, managed) in changes {
            // Both give back what the profile had, which is what undoing needs.
            let was = if managed {
                let safe = match network.settings(&id).await {
                    Ok(now) => self.keep_original(&id, now),
                    Err(error) => Err(CommandError::Network(error.to_string())),
                };
                if let Err(error) = safe {
                    failure = Some(error);
                    break;
                }
                network.manage(&id).await
            } else {
                let saved = original.get(&id).copied().unwrap_or(SavedProfile::DEFAULT);
                network
                    .restore(&id, &saved)
                    .await
                    .map(|()| SavedProfile::SPLIT)
            };
            match was {
                Ok(was) => done.push((id, was)),
                Err(error) => {
                    failure = Some(CommandError::Network(error.to_string()));
                    break;
                }
            }
        }
        if failure.is_none()
            && let Err(error) = config.save(&self.paths.config)
        {
            failure = Some(CommandError::Storage(error.to_string()));
        }
        if let Some(failure) = failure {
            for (id, was) in done {
                if let Err(error) = network.restore(&id, &was).await {
                    warn!(%error, "a profile could not be put back");
                    return Err(failure);
                }
            }
            // Every profile is as it was, so nothing new has to be remembered.
            self.state.saved = original;
            self.store();
            return Err(failure);
        }

        self.config = config;
        let mut to_restart = Vec::new();
        for (id, was) in done {
            let managed = self.config.vpns.get(&id).is_some_and(|to| to.managed);
            let saved = if managed {
                *self.state.saved.entry(id.clone()).or_insert(was)
            } else {
                self.state
                    .saved
                    .remove(&id)
                    .unwrap_or(SavedProfile::DEFAULT)
            };
            if saved != SavedProfile::SPLIT {
                to_restart.push(id);
            }
        }
        for (id, vpn) in &mut self.vpns {
            vpn.config = self.config.vpns.get(id).copied().unwrap_or_default();
        }
        match removed {
            Removed::Keep => {}
            Removed::Clear => self.removed = None,
            Removed::Replace(index, rule) => {
                // Its addresses stay for an undo; those of the one before do not.
                if let Some((_, previous)) = self.removed.replace((index, rule)) {
                    self.state.learned.forget(previous.id);
                }
            }
        }
        self.store();
        for id in to_restart {
            if let Err(error) = self.restart(&id).await {
                warn!(%error, "a VPN could not be reconnected");
            }
        }
        for id in resolve {
            self.refresh_names(Some(*id));
        }
        Ok(())
    }

    async fn turn_vpn(&mut self, id: &VpnId, on: bool) -> Result<(), CommandError> {
        let network = self.outside.system.network.clone();
        let vpn = self.vpns.get_mut(id).ok_or(CommandError::UnknownVpn)?;
        if on {
            vpn.auth_failed = false;
            vpn.backoff.reset();
            vpn.wanted = true;
            vpn.connect_once = true;
            vpn.retry_at = None;
            return Ok(());
        }
        if vpn.state != VpnState::Down {
            network
                .disconnect(id)
                .await
                .map_err(|e| CommandError::Network(e.to_string()))?;
        }
        vpn.give_up();
        vpn.leaving = vpn.state != VpnState::Down;
        Ok(())
    }

    /// Makes sure a VPN managed since an earlier run does not carry all traffic.
    pub(super) async fn split(&mut self, id: &VpnId) -> Result<(), NmError> {
        let network = self.outside.system.network.clone();
        let now = network.settings(id).await?;
        // If what it had is lost, this is our own change, not the user's.
        let original = if now == SavedProfile::SPLIT {
            SavedProfile::DEFAULT
        } else {
            now
        };
        if let Err(error) = self.keep_original(id, original) {
            warn!(%error, "a VPN is left as it is");
            return Ok(());
        }
        let was = network.manage(id).await?;
        if was == SavedProfile::SPLIT {
            Ok(())
        } else {
            self.restart(id).await
        }
    }

    /// Stops managing a VPN over PPP. An earlier version could begin to, and
    /// that took its default route away without giving it any other.
    pub(super) async fn release(&mut self, id: &VpnId) -> Result<(), CommandError> {
        let refused = |error: NmError| CommandError::Network(error.to_string());
        let network = self.outside.system.network.clone();
        let now = network.settings(id).await.map_err(refused)?;
        let saved = self.state.saved.get(id).copied();
        // Without a note of what it had, only our own change is undone.
        let ours = saved.is_some() || now == SavedProfile::SPLIT;
        let original = saved.unwrap_or(SavedProfile::DEFAULT);
        if ours {
            network.restore(id, &original).await.map_err(refused)?;
        }
        let mut config = self.config.clone();
        let settings = config.vpns.entry(id.clone()).or_default();
        settings.managed = false;
        settings.traffic = Traffic::Chosen;
        let settings = *settings;
        // What it had is forgotten last, so that another start can finish this.
        let stored = config.save(&self.paths.config);
        stored.map_err(|error| CommandError::Storage(error.to_string()))?;
        self.config = config;
        self.state.saved.remove(id);
        let vpn = self.vpns.get_mut(id).ok_or(CommandError::UnknownVpn)?;
        vpn.config = settings;
        let detail = vpn.name.clone();
        self.record(Note {
            origin: Origin::Daemon,
            action: "vpn-release",
            detail,
        });
        if ours && original != SavedProfile::SPLIT {
            self.restart(id).await.map_err(refused)?;
        }
        Ok(())
    }

    /// Writes down what a profile has before it is changed for the first time.
    /// Without that nobody could give it back.
    fn keep_original(&mut self, id: &VpnId, now: SavedProfile) -> Result<(), CommandError> {
        if self.state.saved.contains_key(id) {
            return Ok(());
        }
        self.state.saved.insert(id.clone(), now);
        if let Err(error) = self.state.save(&self.paths.state) {
            self.state.saved.remove(id);
            return Err(CommandError::Storage(error.to_string()));
        }
        self.stored = self.state.clone();
        Ok(())
    }

    async fn restart(&mut self, id: &VpnId) -> Result<(), NmError> {
        let Some(vpn) = self.vpns.get_mut(id) else {
            return Ok(());
        };
        if vpn.state == VpnState::Down {
            return Ok(());
        }
        vpn.expect_restart();
        self.outside.system.network.disconnect(id).await
    }

    /// Writes the state file if it changed.
    pub(super) fn store(&mut self) {
        if self.state != self.stored {
            match self.state.save(&self.paths.state) {
                Ok(()) => self.stored = self.state.clone(),
                Err(error) => warn!(%error, "the state could not be saved"),
            }
        }
    }
}

fn refuse(target: &str, error: &RuleError) -> CommandError {
    match error {
        RuleError::Duplicate(_) => CommandError::Duplicate(target.to_owned()),
        RuleError::OnlyTailscale => CommandError::OnlyTailscale(target.to_owned()),
        RuleError::Forbidden(_) => CommandError::Forbidden(format!("{target}: {error}")),
        RuleError::Invalid(_) => CommandError::Invalid(format!("{target:?}: {error}")),
    }
}
