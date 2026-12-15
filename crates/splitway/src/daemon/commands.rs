//! Changes the user asks for.

use splitway_core::{Config, RuleError, Target, VpnConfig, VpnId};
use splitway_nm::{NmError, VpnState};
use tracing::warn;

use super::{Command, CommandError, Outcome, engine::Engine};

impl Engine {
    pub(super) async fn execute(&mut self, command: Command) -> Result<Outcome, CommandError> {
        let unchanged = Outcome::default();
        let changed = Outcome {
            changed: true,
            ..Outcome::default()
        };
        match command {
            Command::AddRule { target, vpn } => self.add_rule(&target, &vpn),
            Command::RemoveRule(id) => {
                let mut config = self.config.clone();
                let removed = config.rules.remove(id).ok_or(CommandError::UnknownRule)?;
                self.commit(config)?;
                // Its addresses stay for an undo; those of the one before do not.
                if let Some((_, previous)) = self.removed.replace(removed) {
                    self.state.learned.forget(previous.id);
                }
                Ok(Outcome {
                    rule: Some(id),
                    ..changed
                })
            }
            Command::UndoRemove => {
                let (index, rule) = self.removed.clone().ok_or(CommandError::NothingToUndo)?;
                let id = rule.id;
                if self.config.rules.iter().any(|r| r.target == rule.target) {
                    return Err(CommandError::Duplicate(rule.target.to_string()));
                }
                let mut config = self.config.clone();
                config.rules.restore(index, rule);
                self.commit(config)?;
                self.removed = None;
                self.refresh_names(Some(id));
                Ok(Outcome {
                    rule: Some(id),
                    ..changed
                })
            }
            Command::SetRuleEnabled(id, enabled) => {
                let rule = self.config.rules.iter().find(|rule| rule.id == id);
                if rule.ok_or(CommandError::UnknownRule)?.enabled == enabled {
                    return Ok(Outcome {
                        rule: Some(id),
                        ..unchanged
                    });
                }
                let mut config = self.config.clone();
                config.rules.set_enabled(id, enabled);
                self.commit(config)?;
                self.refresh_names(Some(id));
                Ok(Outcome {
                    rule: Some(id),
                    ..changed
                })
            }
            Command::SetVpnOn(id, on) => self.set_vpn_on(&id, on).await,
            Command::SetVpnConfig(id, config) => self.set_vpn_config(id, config).await,
            // The engine takes these apart, because they must not block it.
            Command::SetTailscaleOn(_) | Command::SwitchTailscale(_) => Ok(unchanged),
            Command::SetNotifications(notifications) => {
                if self.config.notifications == notifications {
                    return Ok(unchanged);
                }
                self.commit(Config {
                    notifications,
                    ..self.config.clone()
                })?;
                Ok(changed)
            }
        }
    }

    fn add_rule(&mut self, target: &str, vpn: &VpnId) -> Result<Outcome, CommandError> {
        if !self.vpns.contains_key(vpn) {
            return Err(CommandError::UnknownVpn);
        }
        let refuse = |error: RuleError| match error {
            RuleError::Forbidden(_) => CommandError::Forbidden(error.to_string()),
            error => CommandError::Invalid(error.to_string()),
        };
        let target: Target = target.parse().map_err(refuse)?;
        let mut config = self.config.clone();
        let (id, warnings) = match config.rules.add(target.clone(), vpn.clone(), &self.local()) {
            Ok(added) => added,
            Err(RuleError::Duplicate(id)) => {
                let same = config
                    .rules
                    .iter()
                    .any(|rule| rule.id == id && rule.vpn == *vpn);
                return if same {
                    Ok(Outcome {
                        rule: Some(id),
                        ..Outcome::default()
                    })
                } else {
                    Err(CommandError::Duplicate(target.to_string()))
                };
            }
            Err(error) => return Err(refuse(error)),
        };
        self.commit(config)?;
        self.refresh_names(Some(id));
        Ok(Outcome {
            changed: true,
            rule: Some(id),
            warnings,
        })
    }

    async fn set_vpn_on(&mut self, id: &VpnId, on: bool) -> Result<Outcome, CommandError> {
        let network = self.outside.system.network.clone();
        let vpn = self.vpns.get_mut(id).ok_or(CommandError::UnknownVpn)?;
        let is_on = vpn.state != VpnState::Down;
        if on {
            if is_on {
                return Ok(Outcome::default());
            }
            vpn.auth_failed = false;
            vpn.backoff.reset();
            vpn.wanted = true;
            vpn.connect_once = true;
            vpn.retry_at = None;
        } else {
            let was_wanted = vpn.wanted;
            if is_on {
                network
                    .disconnect(id)
                    .await
                    .map_err(|e| CommandError::Network(e.to_string()))?;
            }
            vpn.give_up();
            return Ok(Outcome {
                changed: is_on || was_wanted,
                ..Outcome::default()
            });
        }
        Ok(Outcome {
            changed: true,
            ..Outcome::default()
        })
    }

    async fn set_vpn_config(&mut self, id: VpnId, to: VpnConfig) -> Result<Outcome, CommandError> {
        let refuse = |error: NmError| CommandError::Network(error.to_string());
        let from = self.vpns.get(&id).ok_or(CommandError::UnknownVpn)?.config;
        if from == to {
            return Ok(Outcome::default());
        }
        let mut config = self.config.clone();
        config.vpns.insert(id.clone(), to);
        self.commit(config)?;
        if let Some(vpn) = self.vpns.get_mut(&id) {
            vpn.config = to;
        }
        let done = match (from.managed, to.managed) {
            (false, true) => self.split(&id).await,
            (true, false) => self.unsplit(&id).await,
            _ => Ok(()),
        };
        if let Err(error) = done {
            let mut config = self.config.clone();
            config.vpns.insert(id.clone(), from);
            self.commit(config)?;
            if let Some(vpn) = self.vpns.get_mut(&id) {
                vpn.config = from;
            }
            return Err(refuse(error));
        }
        Ok(Outcome {
            changed: true,
            ..Outcome::default()
        })
    }

    /// Stops a VPN from carrying all traffic, reconnecting it if it already does.
    pub(super) async fn split(&mut self, id: &VpnId) -> Result<(), NmError> {
        let was = self.outside.system.network.manage(id).await?;
        let was_split = was.never_default4 && was.never_default6;
        // Only the first value is the user's: later ones may be our own.
        self.state.saved.entry(id.clone()).or_insert(was);
        self.store();
        if was_split {
            Ok(())
        } else {
            self.restart(id).await
        }
    }

    /// Gives a VPN its original settings back, reconnecting it to apply them.
    async fn unsplit(&mut self, id: &VpnId) -> Result<(), NmError> {
        if let Some(saved) = self.state.saved.get(id).copied() {
            self.outside.system.network.restore(id, &saved).await?;
            self.state.saved.remove(id);
            self.store();
            if !(saved.never_default4 && saved.never_default6) {
                return self.restart(id).await;
            }
        }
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

    fn commit(&mut self, config: Config) -> Result<(), CommandError> {
        config
            .save(&self.paths.config)
            .map_err(|e| CommandError::Storage(e.to_string()))?;
        self.config = config;
        Ok(())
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
