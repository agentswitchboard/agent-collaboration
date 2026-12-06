//! Test support: what the link driver is waiting for when it waits on time, published by the
//! driver itself in the poll that parks it and in the poll that wakes it. A journey driving a
//! manual clock reads it to move time only while the driver is parked on time, never under a
//! dial, a handshake or a registration in flight. A driver run outside `observe_driver_waits`
//! publishes nothing.

use std::future::Future;

use router_clock::ClockInstant;
use tokio::sync::watch;

/// What the link driver waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriverWait {
    /// Working, or waiting on I/O as well as on time.
    Busy,
    /// No socket open: parked until `until` on a redial backoff, a lease retry or a fault
    /// retry, with nothing else to do.
    SocketlessRetry { until: ClockInstant },
    /// A welcomed socket whose run registration waits for its retry at `until`; the socket's
    /// own reads and timers still run.
    RegistrationRetry { until: ClockInstant },
    /// A registered socket with nothing of its own in flight: no heartbeat unanswered, no
    /// request, call or receipt awaiting Central, no lease acquisition or renewal, no lane
    /// write awaiting its reply, and no Mac call awaiting or holding its answer. It waits for
    /// Central's frames and its own timers.
    Idle,
}

tokio::task_local! {
    static DRIVER_WAITS: watch::Sender<DriverWait>;
}

/// Runs `driver` (a link driver's `run`) publishing its waits to `observer`.
pub async fn observe_driver_waits<Driver: Future>(
    observer: watch::Sender<DriverWait>,
    driver: Driver,
) -> Driver::Output {
    DRIVER_WAITS.scope(observer, driver).await
}

/// Publishes the driver's wait to the journey observing it, if one is.
pub(crate) fn publish_driver_wait(wait: DriverWait) {
    let _ = DRIVER_WAITS.try_with(|observer| {
        observer.send_if_modified(|current| {
            if *current == wait {
                return false;
            }
            *current = wait;
            true
        });
    });
}
