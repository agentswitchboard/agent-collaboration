#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The sleeping parent's approval-notice wake policy (T-0257), as a pure state machine with no
//! I/O, locks, or clock reads.
//!
//! When every awake tier answers `NotHere` for an open, Router-managed session, notices wait
//! here in one [`NoticeBatch`] (the same 64-id cap and `overflowed` flag as [`BusyNotices`]).
//! Each sleeping session has at most one wake at a time, however many notices arrive. A load
//! that succeeds hands the whole batch over to the live run's busy queue under the same lock.
//! A load that fails for now retries on the injected clock (`15 s, 30 s, 1 m, 2 m, 4 m`, then
//! every `5 m`), or immediately when a new notice for that session arrives, until an hour has
//! passed since the last notice was kept (Central's own approval window). A duplicate already
//! held in the batch changes nothing and starts nothing.

use std::{collections::BTreeMap, time::Duration};

use crate::{approval_notice_queue::NoticeBatch, monotonic_instant::MonotonicInstant};

/// Backoff delays between failed wake attempts: 15 s, 30 s, 1 m, 2 m, 4 m, then 5 m.
pub const WAKE_BACKOFF_SCHEDULE: &[Duration] = &[
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(240),
    Duration::from_secs(300),
];

/// An hour after the last notice was kept, every request in the batch has reached Central's
/// approval window (`APPROVAL_WINDOW_HOURS`), so waiting stops.
pub const WAKE_EXPIRY_WINDOW: Duration = Duration::from_secs(60 * 60);

/// State of one sleeping session's wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakePhase {
    Loading {
        attempt: u32,
    },
    Waiting {
        until: MonotonicInstant,
        attempt: u32,
    },
}

/// What keeping a notice for a sleeping session tells the caller to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeKeep {
    /// First notice for this sleeping session: start its one wake task (`attempt = 1`).
    StartWake { attempt: u32 },
    /// A wake task is already loading: the id joined its batch, nothing new starts.
    JoinedLoading,
    /// A wake task was waiting between retries: it moved to `Loading { attempt }` and the
    /// caller wakes that waiting task at once.
    WakeNow { attempt: u32 },
    /// The id was already in the kept batch: nothing changed, nothing starts.
    Duplicate,
}

/// How one wake load attempt ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WakeLoadEnd<Id> {
    /// The session is loaded and ready to hand over to its live run.
    Loaded,
    /// The session can never be loaded (no record, unsupported, session not found, closed, or
    /// archived).
    GoneForGood,
    /// The session is live elsewhere; the caller asked the awake tiers and names every id that
    /// answered `Received` or `NotKnown` so it leaves the batch.
    LiveElsewhere { settled: Vec<Id> },
    /// Temporary failure (runtime away, refused, store unreadable, or live run gone right after
    /// load): wait and try again.
    FailedForNow,
}

/// What the wake task does after an event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WakeAction<Id> {
    /// Run load attempt `attempt`.
    Load { attempt: u32 },
    /// Wait until `until` on the injected clock (or until a new notice wakes the task).
    Wait {
        until: MonotonicInstant,
        attempt: u32,
    },
    /// Move this batch into the live run's `BusyNotices` queue; the wake ends.
    HandOver(NoticeBatch<Id>),
    /// Give up permanently (log request ids and enqueue fallback nudge); the wake ends.
    GiveUp(NoticeBatch<Id>),
    /// One hour passed since the last kept notice (log request ids); the wake ends.
    Expired(NoticeBatch<Id>),
    /// Nothing more to do (every id settled elsewhere, already ended, or stale attempt).
    Done,
}

struct SessionWake<Id> {
    batch: NoticeBatch<Id>,
    phase: WakePhase,
    last_kept_at: MonotonicInstant,
}

/// Every sleeping session's pending approval wake on this Mac, keyed by Central session id.
pub struct WakingNotices<Key, Id> {
    sessions: BTreeMap<Key, SessionWake<Id>>,
}

impl<Key, Id> Default for WakingNotices<Key, Id> {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
        }
    }
}

/// Backoff delay after `attempt` failed (`1` -> 15 s, `2` -> 30 s, ..., `>= 6` -> 5 m).
#[must_use]
pub fn wake_backoff_for_attempt(attempt: u32) -> Duration {
    let index = usize::try_from(attempt.saturating_sub(1))
        .unwrap_or(usize::MAX)
        .min(WAKE_BACKOFF_SCHEDULE.len().saturating_sub(1));
    WAKE_BACKOFF_SCHEDULE
        .get(index)
        .copied()
        .unwrap_or(Duration::from_secs(300))
}

impl<Key: Ord + Clone, Id: Eq> WakingNotices<Key, Id> {
    /// Keeps `id` for a sleeping `key` at `now`.
    ///
    /// A duplicate already held in the batch changes nothing and returns `WakeKeep::Duplicate`.
    /// A new notice while `Waiting` advances to `Loading` and asks the caller to wake the
    /// waiting task immediately; a new notice while `Loading` joins the batch.
    pub fn keep(&mut self, key: &Key, id: Id, now: MonotonicInstant) -> WakeKeep {
        if let Some(entry) = self.sessions.get_mut(key) {
            if entry.batch.contains(&id) {
                return WakeKeep::Duplicate;
            }
            entry.batch.add(id);
            entry.last_kept_at = now;
            return match entry.phase {
                WakePhase::Loading { .. } => WakeKeep::JoinedLoading,
                WakePhase::Waiting { attempt, .. } => {
                    let next = attempt.saturating_add(1);
                    entry.phase = WakePhase::Loading { attempt: next };
                    WakeKeep::WakeNow { attempt: next }
                }
            };
        }
        let mut batch = NoticeBatch::default();
        batch.add(id);
        self.sessions.insert(
            key.clone(),
            SessionWake {
                batch,
                phase: WakePhase::Loading { attempt: 1 },
                last_kept_at: now,
            },
        );
        WakeKeep::StartWake { attempt: 1 }
    }

    /// True when `id` is currently held in `key`'s waking batch.
    pub fn holds(&self, key: &Key, id: &Id) -> bool {
        self.sessions
            .get(key)
            .is_some_and(|entry| entry.batch.contains(id))
    }

    /// True when `key` currently has an active wake.
    pub fn is_active(&self, key: &Key) -> bool {
        self.sessions.contains_key(key)
    }

    /// Current wake phase of `key`, if active.
    pub fn phase(&self, key: &Key) -> Option<WakePhase> {
        self.sessions.get(key).map(|entry| entry.phase)
    }

    /// Snapshot of the ids currently waiting for `key`, in arrival order.
    pub fn batch_ids(&self, key: &Key) -> Vec<Id>
    where
        Id: Clone,
    {
        self.sessions
            .get(key)
            .map(|entry| entry.batch.ids().to_vec())
            .unwrap_or_default()
    }

    /// Records how load attempt `attempt` for `key` ended at `now`.
    pub fn on_load_ended(
        &mut self,
        key: &Key,
        attempt: u32,
        outcome: WakeLoadEnd<Id>,
        now: MonotonicInstant,
    ) -> WakeAction<Id> {
        let Some(current) = self.sessions.get(key) else {
            return WakeAction::Done;
        };
        if current.phase != (WakePhase::Loading { attempt }) {
            return WakeAction::Done;
        }
        match outcome {
            WakeLoadEnd::Loaded => self
                .sessions
                .remove(key)
                .map_or(WakeAction::Done, |entry| WakeAction::HandOver(entry.batch)),
            WakeLoadEnd::GoneForGood => self
                .sessions
                .remove(key)
                .map_or(WakeAction::Done, |entry| WakeAction::GiveUp(entry.batch)),
            WakeLoadEnd::LiveElsewhere { settled } => {
                if let Some(entry) = self.sessions.get_mut(key) {
                    entry.batch.retain_ids(|id| !settled.contains(id));
                    if entry.batch.is_empty() {
                        self.sessions.remove(key);
                        return WakeAction::Done;
                    }
                }
                self.schedule_retry(key, attempt, now)
            }
            WakeLoadEnd::FailedForNow => self.schedule_retry(key, attempt, now),
        }
    }

    /// Evaluates `key` when its retry clock reaches `now` (or after a wakeup signal).
    pub fn on_time_reached(&mut self, key: &Key, now: MonotonicInstant) -> WakeAction<Id> {
        let Some(entry) = self.sessions.get_mut(key) else {
            return WakeAction::Done;
        };
        match entry.phase {
            WakePhase::Loading { attempt } => WakeAction::Load { attempt },
            WakePhase::Waiting { until, attempt } => {
                let deadline = entry.last_kept_at.after(WAKE_EXPIRY_WINDOW);
                if now >= deadline {
                    return self
                        .sessions
                        .remove(key)
                        .map_or(WakeAction::Done, |removed| {
                            WakeAction::Expired(removed.batch)
                        });
                }
                if now >= until {
                    let next = attempt.saturating_add(1);
                    entry.phase = WakePhase::Loading { attempt: next };
                    WakeAction::Load { attempt: next }
                } else {
                    WakeAction::Wait { until, attempt }
                }
            }
        }
    }

    /// Ends `key`'s wake because the session closed or archived.
    pub fn on_closed(&mut self, key: &Key) -> WakeAction<Id> {
        self.sessions
            .remove(key)
            .map_or(WakeAction::Done, |entry| WakeAction::GiveUp(entry.batch))
    }

    /// Ends `key`'s wake because the Host is stopping. Unread notices remain in Central.
    pub fn on_stopped(&mut self, key: &Key) -> Option<NoticeBatch<Id>> {
        self.sessions.remove(key).map(|entry| entry.batch)
    }

    fn schedule_retry(&mut self, key: &Key, attempt: u32, now: MonotonicInstant) -> WakeAction<Id> {
        let Some(entry) = self.sessions.get_mut(key) else {
            return WakeAction::Done;
        };
        let deadline = entry.last_kept_at.after(WAKE_EXPIRY_WINDOW);
        if now >= deadline {
            return self
                .sessions
                .remove(key)
                .map_or(WakeAction::Done, |removed| {
                    WakeAction::Expired(removed.batch)
                });
        }
        let candidate = now.after(wake_backoff_for_attempt(attempt));
        let until = candidate.min(deadline);
        entry.phase = WakePhase::Waiting { until, attempt };
        WakeAction::Wait { until, attempt }
    }
}

#[cfg(test)]
#[path = "approval_notice_wake_test.rs"]
mod tests;
