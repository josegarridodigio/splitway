//! When to try a lost VPN again.

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(5);
const LAST: Duration = Duration::from_mins(5);

/// Waits twice as long after each failure.
#[derive(Debug, Default)]
pub(super) struct Backoff {
    attempts: u32,
}

impl Backoff {
    pub(super) fn next(&mut self) -> Duration {
        let delay = FIRST.saturating_mul(2u32.saturating_pow(self.attempts));
        self.attempts = self.attempts.saturating_add(1);
        delay.min(LAST)
    }

    pub(super) fn reset(&mut self) {
        self.attempts = 0;
    }
}
