//! Moves a journey's one manual clock only while every running Mac's link driver is parked on
//! time, never while a heartbeat, a lease renewal, a dial or a frame's answer is in flight over
//! the real socket. A long move goes in bounded steps, each taken only once every driver is
//! parked again, so the link's own timers see time pass as they would in a running process.
#![expect(
    clippy::panic,
    reason = "A journey stops at a driver that ends or a clock that cannot move."
)]

use std::time::Duration;

use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use switchboard_central_link::driver_wait::DriverWait;
use tokio::sync::watch;

/// The longest single move; a heartbeat or renewal timer falls inside at most one step.
const MAX_STEP: Duration = Duration::from_secs(10);

/// Moves the clock to `to`, step by step, waiting before each step for every driver in
/// `drivers` to be parked on time. A driver parked on a retry is moved no further than its
/// retry, so it runs before time passes it.
pub(super) async fn advance_quietly(
    clock: &ManualClock,
    drivers: &mut [&mut watch::Receiver<DriverWait>],
    to: ClockInstant,
) {
    while clock.monotonic_now() < to {
        let now = clock.monotonic_now();
        let mut step_to = to.min(now.after(MAX_STEP));
        for driver in drivers.iter_mut() {
            let parked = *driver
                .wait_for(|wait| match wait {
                    DriverWait::Busy => false,
                    DriverWait::Idle => true,
                    DriverWait::SocketlessRetry { until }
                    | DriverWait::RegistrationRetry { until } => *until > now,
                })
                .await
                .unwrap_or_else(|_| panic!("a link driver stopped while the journey waited"));
            if let DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until } =
                parked
            {
                step_to = step_to.min(until);
            }
        }
        clock
            .advance(step_to.saturating_duration_since(now))
            .unwrap_or_else(|_| panic!("the manual clock cannot move to {step_to:?}"));
        // Let each driver woken by the move take its turn before the next wait reads it.
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
    }
}
