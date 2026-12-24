//! The Host's injected runtime clock, seen through a chrono-free port.
use std::{future::Future, pin::Pin, time::Duration};

pub type ClockSleep<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Wall time in Unix milliseconds and a sleep on the same injected clock. The Host
/// bridges its `RuntimeClock`; tests drive a manual clock. Nothing here reads native time.
pub trait AntigravityClock: Send + Sync {
    fn now_ms(&self) -> i64;
    fn sleep_for(&self, delay: Duration) -> ClockSleep<'_>;
}

/// `None` when the injected clock reaches `delay` first. The budget starts here, and
/// dropping `work` on expiry drops whatever it owns (a spawned child is killed on drop).
pub(crate) async fn within<T>(
    clock: &dyn AntigravityClock,
    delay: Duration,
    work: impl Future<Output = T>,
) -> Option<T> {
    let deadline = clock.sleep_for(delay);
    tokio::select! {
        biased;
        value = work => Some(value),
        () = deadline => None,
    }
}
