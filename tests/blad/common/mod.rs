//! Shared, load-tolerant timing and failure-classification support for the
//! Blad integration suites in this directory.
//!
//! These suites drive real viewer child processes over PTYs while other tests
//! run concurrently on the same machine. Under heavy load a correctly
//! behaving viewer can simply be descheduled for seconds, so every wait
//! budget here is [`TEST_TIMEOUT_FACTOR`] times the original healthy budget.
//! Healthy tests never notice the difference because budgets are only
//! consumed while actually waiting; only slow or wedged viewers pay, and they
//! now fail with an explicit [`is_timeout_panic`]-classifiable message
//! instead of a bare deadline, which lets the nextest configuration retry
//! exactly the tests that timed out.
//!
//! The nextest configuration mirrors [`TEST_TIMEOUT_FACTOR`] for its own
//! slow-test timeout; keep the two in sync.

use std::time::{Duration, Instant};

/// Scaling applied to every wait budget in the integration suites, and
/// mirrored by `.config/nextest.toml` (`slow-timeout`), so a load spike
/// slows the whole pipeline uniformly instead of tripping a single layer
/// first.
pub const TEST_TIMEOUT_FACTOR: u32 = 6;

/// Scales a wait budget expressed in whole seconds.
pub const fn scaled_secs(secs: u64) -> Duration {
    Duration::from_secs(secs * TEST_TIMEOUT_FACTOR as u64)
}

/// Scales a wait budget expressed in milliseconds.
pub const fn scaled_millis(millis: u64) -> Duration {
    Duration::from_millis(millis * TEST_TIMEOUT_FACTOR as u64)
}

/// Stable tag embedded in every timeout panic raised through this module and
/// searched by the nextest retry override.
pub const TIMEOUT_CLASS: &str = "blad-test-timeout";

/// Classifies a nextest/libtest failure message as a wait-budget timeout, as
/// opposed to an ordinary assertion failure, so retries can be scoped to
/// timeouts only.
pub fn is_timeout_panic(message: &str) -> bool {
    message.contains(&format!("timeout class={TIMEOUT_CLASS}"))
}

/// Panics with the shared, retry-classifiable timeout message.
#[cold]
#[inline(never)]
pub fn timeout(context: &str) -> ! {
    panic!("timeout class={TIMEOUT_CLASS}: {context}");
}

/// A monotonic deadline with a shared, retry-classifiable timeout panic.
pub struct Deadline {
    until: Instant,
}

impl Deadline {
    /// Creates a deadline `budget` from now.
    pub fn new(budget: Duration) -> Self {
        Self {
            until: Instant::now() + budget,
        }
    }

    /// Whether the budget has not yet expired.
    pub fn remaining(&self) -> bool {
        Instant::now() < self.until
    }

    /// The time left before the deadline expires, saturating at zero.
    #[allow(dead_code)] // Shared surface; not every consumer needs it yet.
    pub fn time_left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Polls `predicate` every `poll_interval` until it holds or the budget
    /// expires.
    ///
    /// On expiry the predicate is re-evaluated one final time before the
    /// shared timeout panic: it may have flipped true between the loop check
    /// and the deadline check, and a condition that became true at the
    /// deadline must still count as satisfied instead of failing the test.
    pub fn wait_until(
        self,
        context: &'static str,
        poll_interval: Duration,
        mut predicate: impl FnMut() -> bool,
    ) {
        while !predicate() {
            if !self.remaining() {
                std::thread::sleep(Duration::from_millis(10));
                if predicate() {
                    return;
                }
                timeout(context);
            }
            std::thread::sleep(poll_interval);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_is_uniform_and_timeout_messages_classify() {
        assert_eq!(scaled_secs(5), Duration::from_secs(30));
        assert_eq!(scaled_millis(10), Duration::from_millis(60));
        assert!(is_timeout_panic(&format!(
            "boom: timeout class={TIMEOUT_CLASS}: x"
        )));
        assert!(!is_timeout_panic("unexpected screen: something else"));
    }

    #[test]
    fn the_grace_poll_rescues_a_predicate_that_flipped_at_the_deadline() {
        let deadline = Deadline::new(Duration::ZERO);
        let mut calls = 0;
        deadline.wait_until("grace context", Duration::from_millis(1), || {
            calls += 1;
            calls >= 2
        });
        assert!(calls >= 2, "the grace poll must re-evaluate the predicate");
    }

    #[test]
    #[should_panic(expected = "timeout class=blad-test-timeout")]
    fn expired_deadlines_panic_with_the_shared_classification() {
        Deadline::new(Duration::ZERO)
            .wait_until("test context", Duration::from_millis(1), || false);
    }
}
