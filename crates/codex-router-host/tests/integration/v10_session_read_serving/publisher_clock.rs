//! Waits for work on other threads and in other processes. A number of loops says nothing about
//! time, so none ends a wait: a slow machine only makes the test slower. What never happens is
//! ended by nextest's own limit, or by the clock where a wait moves it.

use router_clock::{ManualClock, RuntimeClock as _};
use std::time::Duration;

/// The publisher combines changes for this long. Its first two retries are not longer.
const FIRST_RETRY: Duration = Duration::from_secs(1);
const PUBLISHER_TIMER: Duration = Duration::from_secs(2);

/// Far more clock time than a publication needs when Central answers.
pub(super) const PUBLISHER_BUDGET: Duration = Duration::from_secs(40);

/// Drive only the registration retry and publisher intervals. Sub-second ticks from other Host tasks cannot spend the publication budget.
/// While Central's answer is on its way no such timer runs, however slow the machine is,
/// so the test neither spends the call's deadline nor gives up on it.
pub(super) fn advance_a_waiting_publisher(clock: &ManualClock) {
    let now = clock.monotonic_now();
    let waiting = clock.active_waits().into_iter().any(|wait| {
        wait.deadline > now
            && wait.first_polled_at.is_some_and(|start| {
                matches!(
                    wait.deadline.saturating_duration_since(start),
                    PUBLISHER_TIMER | FIRST_RETRY
                )
            })
    });
    if waiting {
        clock.advance(PUBLISHER_TIMER).expect("publisher timer");
    }
}

/// Resolves when `happened` is true. The clock stands still.
pub(super) async fn until(happened: impl Fn() -> bool) {
    while !happened() {
        tokio::task::yield_now().await;
    }
}
