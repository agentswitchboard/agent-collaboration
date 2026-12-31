use crate::ClockInstant;
use chrono::{DateTime, Utc};
use runtime_primitives::Clock;

/// UTC and elapsed time have distinct meanings but one injected owner.
///
/// ```compile_fail,E0599
/// fn no_delay(now: &dyn router_clock::ClockNow) {
///     now.sleep_for(std::time::Duration::ZERO);
/// }
/// ```
/// ```compile_fail,E0599
/// fn no_deadline(now: &dyn router_clock::ClockNow) {
///     now.sleep_until(now.monotonic_now());
/// }
/// ```
pub trait ClockNow: Clock {
    fn utc_now(&self) -> DateTime<Utc>;
    fn monotonic_now(&self) -> ClockInstant;
}
