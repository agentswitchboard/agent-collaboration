//! Shared test time; it never reads a native clock or arms a native timer.
use crate::{ClockInstant, RuntimeClock};
use chrono::{DateTime, Utc};
use runtime_primitives::{Clock, SyncTime};
use std::{collections::BTreeSet, future::Future, pin::Pin, time::Duration};
use tokio::sync::watch;

#[derive(Clone, Copy)]
struct ClockReading {
    utc: DateTime<Utc>,
    elapsed: ClockInstant,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct SleepCheck {
    deadline: ClockInstant,
    checked_at: ClockInstant,
}

#[derive(Debug, thiserror::Error)]
#[error("the manual clock advance exceeds its UTC or elapsed range")]
pub struct ClockAdvanceError;

/// The manual clock distinguishes each wait's construction, first poll and drop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitRegistration {
    pub id: usize,
    pub deadline: ClockInstant,
    pub first_polled_at: Option<ClockInstant>,
    pub dropped: bool,
}

#[derive(Default)]
struct WaitHistory {
    records: Vec<WaitRegistration>,
    active: BTreeSet<usize>,
}

pub struct ManualClock {
    reading: watch::Sender<ClockReading>,
    // A day of link renewals revisits every live sleep at each clock step.
    // Keep all observations without scanning the entire history on every poll.
    checks: watch::Sender<BTreeSet<SleepCheck>>,
    registrations: watch::Sender<WaitHistory>,
}

impl ManualClock {
    #[must_use]
    pub fn new(utc: DateTime<Utc>) -> Self {
        Self {
            reading: watch::channel(ClockReading {
                utc,
                elapsed: ClockInstant::ZERO,
            })
            .0,
            checks: watch::channel(BTreeSet::new()).0,
            registrations: watch::channel(WaitHistory::default()).0,
        }
    }

    pub fn starting_at(utc: SyncTime) -> Result<Self, ClockAdvanceError> {
        DateTime::from_timestamp_millis(utc.unix_millis())
            .map(Self::new)
            .ok_or(ClockAdvanceError)
    }

    pub fn advance(&self, step: Duration) -> Result<(), ClockAdvanceError> {
        let delta = chrono::Duration::from_std(step).map_err(|_| ClockAdvanceError)?;
        let mut result = Ok(());
        self.reading.send_modify(|reading| {
            match (
                reading.utc.checked_add_signed(delta),
                reading.elapsed.checked_add(step),
            ) {
                (Some(utc), Some(elapsed)) => *reading = ClockReading { utc, elapsed },
                _ => result = Err(ClockAdvanceError),
            }
        });
        result
    }

    /// Models a corrected wall clock without rewinding elapsed deadlines.
    pub fn set_utc(&self, utc: DateTime<Utc>) {
        self.reading.send_modify(|reading| reading.utc = utc);
    }

    pub fn advance_to(&self, deadline: SyncTime) -> Result<(), ClockAdvanceError> {
        let step_ms = deadline
            .unix_millis()
            .checked_sub(self.now().unix_millis())
            .and_then(|step| u64::try_from(step).ok())
            .ok_or(ClockAdvanceError)?;
        self.advance(Duration::from_millis(step_ms))
    }

    /// A causal observation: this deadline was checked at the current manual time
    /// and was not due. A direct native wait cannot produce this observation.
    pub async fn not_due_check_now(&self, deadline: ClockInstant) {
        let expected = SleepCheck {
            deadline,
            checked_at: self.monotonic_now(),
        };
        let mut checks = self.checks.subscribe();
        let _ = checks.wait_for(|checks| checks.contains(&expected)).await;
    }

    #[must_use]
    pub fn has_not_due_check_now(&self, deadline: ClockInstant) -> bool {
        self.checks.borrow().contains(&SleepCheck {
            deadline,
            checked_at: self.monotonic_now(),
        })
    }

    /// Returns the registration index for the next constructed wait.
    #[must_use]
    pub fn wait_checkpoint(&self) -> usize {
        self.registrations.borrow().records.len()
    }

    /// Outstanding waits in registration order, including unpolled waits.
    /// Long clock drives need these at every step, even for earlier deadlines.
    #[must_use]
    pub fn active_waits(&self) -> Vec<WaitRegistration> {
        let history = self.registrations.borrow();
        history
            .active
            .iter()
            .filter_map(|id| history.records.get(*id).copied())
            .collect()
    }

    #[must_use]
    pub fn wait_registrations_since(&self, checkpoint: usize) -> Vec<WaitRegistration> {
        self.registrations
            .borrow()
            .records
            .iter()
            .skip(checkpoint)
            .copied()
            .collect()
    }

    /// Waits until a registered sleep wait has been dropped.
    pub async fn wait_until_dropped(&self, wait_id: usize) {
        let mut registrations = self.registrations.subscribe();
        let _ = registrations
            .wait_for(|regs| regs.records.get(wait_id).is_some_and(|reg| reg.dropped))
            .await;
    }

    fn register_wait(&self, deadline: ClockInstant) -> ObserveWaitDrop<'_> {
        let mut id = 0;
        self.registrations.send_modify(|registrations| {
            id = registrations.records.len();
            registrations.active.insert(id);
            registrations.records.push(WaitRegistration {
                id,
                deadline,
                first_polled_at: None,
                dropped: false,
            });
        });
        ObserveWaitDrop { clock: self, id }
    }

    fn record_sleep_check(&self, check: SleepCheck) {
        self.checks.send_if_modified(|checks| checks.insert(check));
    }
}

struct ObserveWaitDrop<'clock> {
    clock: &'clock ManualClock,
    id: usize,
}

impl ObserveWaitDrop<'_> {
    fn record_first_poll(&self) {
        let now = self.clock.monotonic_now();
        self.clock.registrations.send_modify(|registrations| {
            if let Some(wait) = registrations.records.get_mut(self.id) {
                wait.first_polled_at = Some(now);
            }
        });
    }
}

impl Drop for ObserveWaitDrop<'_> {
    fn drop(&mut self) {
        self.clock.registrations.send_modify(|registrations| {
            registrations.active.remove(&self.id);
            if let Some(wait) = registrations.records.get_mut(self.id) {
                wait.dropped = true;
            }
        });
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.utc_now().timestamp_millis())
    }
}

use crate::ClockNow;
impl ClockNow for ManualClock {
    fn utc_now(&self) -> DateTime<Utc> {
        self.reading.borrow().utc
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.reading.borrow().elapsed
    }
}

impl RuntimeClock for ManualClock {
    fn has_not_due_check_now(&self, deadline: ClockInstant) -> bool {
        ManualClock::has_not_due_check_now(self, deadline)
    }

    fn wall_deadline(&self, deadline: SyncTime) -> ClockInstant {
        // One snapshot prevents an advance between the UTC and elapsed reads
        // from adding that advance to the remaining delay.
        let reading = *self.reading.borrow();
        let remaining_ms = deadline
            .unix_millis()
            .saturating_sub(reading.utc.timestamp_millis());
        reading.elapsed.after(Duration::from_millis(
            u64::try_from(remaining_ms).unwrap_or(0),
        ))
    }

    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let observe_drop = self.register_wait(deadline);
        Box::pin(async move {
            let observe_drop = observe_drop;
            observe_drop.record_first_poll();
            let mut changes = self.reading.subscribe();
            loop {
                let now = changes.borrow_and_update().elapsed;
                if now >= deadline {
                    return;
                }
                self.record_sleep_check(SleepCheck {
                    deadline,
                    checked_at: now,
                });
                if changes.changed().await.is_err() {
                    return;
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "manual_clock_test.rs"]
mod tests;
