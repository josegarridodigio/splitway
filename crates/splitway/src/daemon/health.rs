//! Whether a connected VPN really carries traffic.

use std::time::Duration;

pub(super) const PROBE_INTERVAL: Duration = Duration::from_secs(15);
const FAILURES_TO_GIVE_UP: u32 = 3;
const SUCCESSES_TO_RECOVER: u32 = 2;

/// The record of one connection's checks.
#[derive(Debug, Default)]
pub(super) struct Health {
    /// Silence means nothing from a server that never spoke.
    answered: bool,
    failures: u32,
    successes: u32,
    unresponsive: bool,
}

impl Health {
    pub(super) fn record(&mut self, alive: bool) {
        if alive {
            self.answered = true;
            self.failures = 0;
            self.successes += 1;
            if self.successes >= SUCCESSES_TO_RECOVER {
                self.unresponsive = false;
            }
        } else if self.answered {
            self.successes = 0;
            self.failures += 1;
            if self.failures >= FAILURES_TO_GIVE_UP {
                self.unresponsive = true;
            }
        }
    }

    pub(super) fn is_responsive(&self) -> bool {
        !self.unresponsive
    }
}
