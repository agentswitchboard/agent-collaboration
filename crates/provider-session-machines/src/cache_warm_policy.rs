#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Clock observations and late-ping tolerances shared by warming adapters.
use crate::MonotonicInstant;
use std::time::Duration;

/// Maximum lateness past a scheduled warm deadline tolerated when scheduling
/// (on session load, policy refresh, or terminal scan) before dropping the missed
/// ping as cold.
pub const SCHEDULE_MISSED_WARM_GRACE: Duration = Duration::from_secs(30);

/// Maximum lateness past an already-armed warm deadline tolerated at fire time
/// (e.g. after host sleep or staggered clock advance) before dropping the missed
/// ping as cold.
#[must_use]
pub fn missed_fire_grace(every: Duration) -> Duration {
    Duration::from_secs(120).min(every / 4)
}

/// One instant observed on both the process's monotonic clock and UTC wall clock.
///
/// On macOS, `std::time::Instant` (`CLOCK_UPTIME_RAW`) pauses during host sleep while
/// UTC advances across sleep. Taking `max(mono_elapsed, utc_elapsed)` catches real
/// host sleep while staying immune to backward NTP jumps (which clamp the UTC delta to
/// zero and fall back to monotonic elapsed time).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WarmInstant {
    pub mono: MonotonicInstant,
    pub utc_ms: i64,
}

impl WarmInstant {
    #[must_use]
    pub const fn new(mono: MonotonicInstant, utc_ms: i64) -> Self {
        Self { mono, utc_ms }
    }

    /// Elapsed duration from `earlier` to `self`, taking the larger of monotonic
    /// elapsed time and non-negative UTC elapsed time.
    #[must_use]
    pub fn elapsed_since(self, earlier: Self) -> Duration {
        let mono_elapsed = self.mono.saturating_duration_since(earlier.mono);
        let utc_delta_ms = self.utc_ms.saturating_sub(earlier.utc_ms).max(0);
        let utc_elapsed = Duration::from_millis(utc_delta_ms.unsigned_abs());
        mono_elapsed.max(utc_elapsed)
    }

    /// Shifts both clocks back by `age`, saturating `mono` at zero.
    #[must_use]
    pub fn before(self, age: Duration) -> Self {
        let age_ms = i64::try_from(age.as_millis()).unwrap_or(i64::MAX);
        Self {
            mono: MonotonicInstant::from_elapsed(self.mono.elapsed().saturating_sub(age)),
            utc_ms: self.utc_ms.saturating_sub(age_ms),
        }
    }
}

#[cfg(test)]
#[path = "cache_warm_policy_test.rs"]
mod tests;
