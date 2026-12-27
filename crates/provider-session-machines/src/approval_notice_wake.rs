#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The sleeping parent's approval-notice wake policy (T-0257), as a pure state machine with no
//! I/O, locks, or clock reads.
//!
//! When every awake tier answers `NotHere` for an open, Router-managed session, notices wait
//! here in one bounded batch (the same 64-id cap and `overflowed` flag as [`BusyNotices`]).
//! Each sleeping session has at most one wake at a time, however many notices arrive. A load
//! that succeeds hands the still-valid batch over to the live run's busy queue under the same
//! lock.
//!
//! Retry pauses (`15 s, 30 s, 1 m, 2 m, 4 m`, then every `5 m`) run on the injected clock's
//! monotonic timeline (or wake immediately when a new notice for that session arrives).
//! Expiry runs on the injected clock's **UTC** timeline, per request: each request expires one
//! hour after it was kept (`WAKE_EXPIRY_WINDOW`, matching Central's `APPROVAL_WINDOW_HOURS`),
//! so a Mac's overnight sleep counts and a later request never extends an older request's
//! hour. Expired requests are pruned and returned for logging and are never given to the Lead.

use std::{collections::BTreeMap, time::Duration};

use crate::{
    approval_notice_queue::{MAX_BUSY_NOTICES, NoticeBatch},
    monotonic_instant::MonotonicInstant,
};

/// Backoff delays between failed wake attempts: 15 s, 30 s, 1 m, 2 m, 4 m, then 5 m.
pub const WAKE_BACKOFF_SCHEDULE: &[Duration] = &[
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(240),
    Duration::from_secs(300),
];

/// Each request expires one hour after it was kept on the injected clock's UTC timeline,
/// matching Central's approval window (`APPROVAL_WINDOW_HOURS`).
pub const WAKE_EXPIRY_WINDOW: Duration = Duration::from_secs(60 * 60);

/// UTC Unix timestamp in milliseconds, supplied by the injected clock's `utc_now()`.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct WakeUtcMillis(i64);

impl WakeUtcMillis {
    #[must_use]
    pub const fn from_millis(millis: i64) -> Self {
        Self(millis)
    }

    #[must_use]
    pub const fn millis(self) -> i64 {
        self.0
    }

    #[must_use]
    pub fn after(self, duration: Duration) -> Self {
        let delta = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        Self(self.0.saturating_add(delta))
    }

    #[must_use]
    pub fn remaining_until(self, deadline: Self) -> Duration {
        let diff = deadline.0.saturating_sub(self.0);
        if diff <= 0 {
            Duration::ZERO
        } else {
            Duration::from_millis(u64::try_from(diff).unwrap_or(u64::MAX))
        }
    }
}

/// Simultaneous monotonic and UTC reading from the single injected clock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WakeClockReading {
    pub monotonic: MonotonicInstant,
    pub utc: WakeUtcMillis,
}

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
    /// First notice for this sleeping session after a transient pre-check failure (such as
    /// an unreadable Claude terminal registry): start its one wake task already parked on
    /// its first backoff pause (`until`, `attempt = 1`).
    StartWakeWaiting {
        until: MonotonicInstant,
        attempt: u32,
    },
    /// A wake task is already loading: the id joined its batch, nothing new starts.
    JoinedLoading,
    /// A wake task was waiting between retries: it moved to `Loading { attempt }` and the
    /// caller wakes that waiting task at once.
    WakeNow { attempt: u32 },
    /// The id was already in the kept batch (and still within its hour): nothing changed.
    Duplicate,
}

/// Result of keeping one notice, including any older entries that had already crossed their
/// one-hour UTC window and should be logged immediately.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeKeepOutcome<Id> {
    pub keep: WakeKeep,
    pub expired: Option<NoticeBatch<Id>>,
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
    /// answered `Received` or `NotKnown` so it leaves the batch. When `give_up_remaining` is
    /// true (for example, an unwritable terminal with Rex fallback enabled), the wake ends
    /// immediately with `WakeAction::GiveUp` for the remaining fresh requests.
    LiveElsewhere {
        settled: Vec<Id>,
        give_up_remaining: bool,
    },
    /// Temporary failure (runtime away, refused, store unreadable, or live run gone right after
    /// load): wait and try again.
    FailedForNow,
}

/// What the wake task does after an event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WakeAction<Id> {
    /// Run load attempt `attempt`.
    Load { attempt: u32 },
    /// Wait until `until` on the injected monotonic clock (or until a new notice wakes the task).
    Wait {
        until: MonotonicInstant,
        attempt: u32,
    },
    /// Move this fresh batch into the live run's `BusyNotices` queue; the wake ends.
    HandOver(NoticeBatch<Id>),
    /// Give up permanently (log request ids and enqueue fallback nudge); the wake ends.
    GiveUp(NoticeBatch<Id>),
    /// Every request in the wake crossed its one-hour UTC window (log request ids); wake ends.
    Expired(NoticeBatch<Id>),
    /// Nothing more to do (every id settled elsewhere, already ended, or stale attempt).
    Done,
}

/// One policy transition: the primary action plus any individual requests that crossed their
/// own one-hour UTC window while fresher requests remained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeStep<Id> {
    pub action: WakeAction<Id>,
    pub expired: Option<NoticeBatch<Id>>,
}

impl<Id> WakeStep<Id> {
    fn only(action: WakeAction<Id>) -> Self {
        Self {
            action,
            expired: None,
        }
    }
}

struct KeptNotice<Id> {
    id: Id,
    kept_at_utc: WakeUtcMillis,
}

struct SessionWake<Id> {
    entries: Vec<KeptNotice<Id>>,
    overflow_last_kept_utc: Option<WakeUtcMillis>,
    phase: WakePhase,
}

impl<Id: Eq> SessionWake<Id> {
    fn contains(&self, id: &Id) -> bool {
        self.entries.iter().any(|entry| &entry.id == id)
    }

    fn add(&mut self, id: Id, now_utc: WakeUtcMillis) {
        if self.contains(&id) {
            return;
        }
        if self.entries.len() < MAX_BUSY_NOTICES {
            self.entries.push(KeptNotice {
                id,
                kept_at_utc: now_utc,
            });
        } else {
            self.overflow_last_kept_utc = Some(now_utc);
        }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.overflow_last_kept_utc.is_none()
    }

    fn into_batch(self) -> NoticeBatch<Id> {
        let ids = self.entries.into_iter().map(|entry| entry.id).collect();
        NoticeBatch::from_parts(ids, self.overflow_last_kept_utc.is_some())
    }

    /// Removes every entry whose own UTC hour has elapsed by `now_utc`.
    fn prune_expired(&mut self, now_utc: WakeUtcMillis) -> Option<NoticeBatch<Id>> {
        let mut expired_ids = Vec::new();
        let mut fresh = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            if now_utc >= entry.kept_at_utc.after(WAKE_EXPIRY_WINDOW) {
                expired_ids.push(entry.id);
            } else {
                fresh.push(entry);
            }
        }
        self.entries = fresh;
        let overflow_expired = self
            .overflow_last_kept_utc
            .is_some_and(|ts| now_utc >= ts.after(WAKE_EXPIRY_WINDOW));
        if overflow_expired {
            self.overflow_last_kept_utc = None;
        }
        let batch = NoticeBatch::from_parts(expired_ids, overflow_expired);
        (!batch.is_empty()).then_some(batch)
    }

    /// Latest UTC deadline among all surviving entries and overflow marker.
    fn latest_deadline_utc(&self) -> Option<WakeUtcMillis> {
        let entry_max = self
            .entries
            .iter()
            .map(|entry| entry.kept_at_utc.after(WAKE_EXPIRY_WINDOW))
            .max();
        let overflow_deadline = self
            .overflow_last_kept_utc
            .map(|ts| ts.after(WAKE_EXPIRY_WINDOW));
        match (entry_max, overflow_deadline) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(d), None) | (None, Some(d)) => Some(d),
            (None, None) => None,
        }
    }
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
    /// First prunes any earlier entries whose own one-hour UTC window already elapsed (returned
    /// in `expired` so the caller logs them). A duplicate still within its hour changes nothing
    /// and never extends its expiry. A new notice while `Waiting` advances to `Loading` and
    /// asks the caller to wake the waiting task immediately.
    pub fn keep(&mut self, key: &Key, id: Id, now: WakeClockReading) -> WakeKeepOutcome<Id> {
        self.keep_inner(key, id, now, false)
    }

    /// Like [`keep`](Self::keep), except when no wake is active yet it starts the wake already
    /// parked on its first backoff pause (used when a Claude terminal lookup was transiently
    /// unreadable so the wake retries on its own pauses instead of hammering the registry).
    pub fn keep_deferred(
        &mut self,
        key: &Key,
        id: Id,
        now: WakeClockReading,
    ) -> WakeKeepOutcome<Id> {
        self.keep_inner(key, id, now, true)
    }

    fn keep_inner(
        &mut self,
        key: &Key,
        id: Id,
        now: WakeClockReading,
        defer_first_try: bool,
    ) -> WakeKeepOutcome<Id> {
        if let Some(entry) = self.sessions.get_mut(key) {
            let expired = entry.prune_expired(now.utc);
            if entry.contains(&id) {
                return WakeKeepOutcome {
                    keep: WakeKeep::Duplicate,
                    expired,
                };
            }
            entry.add(id, now.utc);
            let keep = match entry.phase {
                WakePhase::Loading { .. } => WakeKeep::JoinedLoading,
                WakePhase::Waiting { attempt, .. } => {
                    let next = attempt.saturating_add(1);
                    entry.phase = WakePhase::Loading { attempt: next };
                    WakeKeep::WakeNow { attempt: next }
                }
            };
            return WakeKeepOutcome { keep, expired };
        }
        let (phase, keep) = if defer_first_try {
            let delay = wake_backoff_for_attempt(1).min(WAKE_EXPIRY_WINDOW);
            let until = now.monotonic.after(delay);
            (
                WakePhase::Waiting { until, attempt: 1 },
                WakeKeep::StartWakeWaiting { until, attempt: 1 },
            )
        } else {
            (
                WakePhase::Loading { attempt: 1 },
                WakeKeep::StartWake { attempt: 1 },
            )
        };
        let mut wake = SessionWake {
            entries: Vec::new(),
            overflow_last_kept_utc: None,
            phase,
        };
        wake.add(id, now.utc);
        self.sessions.insert(key.clone(), wake);
        WakeKeepOutcome {
            keep,
            expired: None,
        }
    }

    /// True when `id` is currently held in `key`'s waking batch.
    pub fn holds(&self, key: &Key, id: &Id) -> bool {
        self.sessions
            .get(key)
            .is_some_and(|entry| entry.contains(id))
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
            .map(|entry| entry.entries.iter().map(|item| item.id.clone()).collect())
            .unwrap_or_default()
    }

    /// Prunes entries whose one-hour UTC window elapsed right before starting load `attempt`.
    /// Returns `WakeAction::Expired` without starting a load when nothing fresh remains.
    pub fn prune_before_load(
        &mut self,
        key: &Key,
        attempt: u32,
        now_utc: WakeUtcMillis,
    ) -> WakeStep<Id> {
        let Some(entry) = self.sessions.get_mut(key) else {
            return WakeStep::only(WakeAction::Done);
        };
        if entry.phase != (WakePhase::Loading { attempt }) {
            return WakeStep::only(WakeAction::Done);
        }
        let expired = entry.prune_expired(now_utc);
        if entry.is_empty() {
            self.sessions.remove(key);
            return match expired {
                Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                None => WakeStep::only(WakeAction::Done),
            };
        }
        WakeStep {
            action: WakeAction::Load { attempt },
            expired,
        }
    }

    /// Records how load attempt `attempt` for `key` ended at `now`.
    pub fn on_load_ended(
        &mut self,
        key: &Key,
        attempt: u32,
        outcome: WakeLoadEnd<Id>,
        now: WakeClockReading,
    ) -> WakeStep<Id> {
        let Some(current) = self.sessions.get_mut(key) else {
            return WakeStep::only(WakeAction::Done);
        };
        if current.phase != (WakePhase::Loading { attempt }) {
            return WakeStep::only(WakeAction::Done);
        }
        match outcome {
            WakeLoadEnd::Loaded => {
                let expired = current.prune_expired(now.utc);
                let Some(removed) = self.sessions.remove(key) else {
                    return WakeStep::only(WakeAction::Done);
                };
                if removed.is_empty() {
                    return match expired {
                        Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                        None => WakeStep::only(WakeAction::Done),
                    };
                }
                WakeStep {
                    action: WakeAction::HandOver(removed.into_batch()),
                    expired,
                }
            }
            WakeLoadEnd::GoneForGood => {
                let expired = current.prune_expired(now.utc);
                let Some(removed) = self.sessions.remove(key) else {
                    return WakeStep::only(WakeAction::Done);
                };
                if removed.is_empty() {
                    return match expired {
                        Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                        None => WakeStep::only(WakeAction::Done),
                    };
                }
                WakeStep {
                    action: WakeAction::GiveUp(removed.into_batch()),
                    expired,
                }
            }
            WakeLoadEnd::LiveElsewhere {
                settled,
                give_up_remaining,
            } => {
                current.entries.retain(|item| !settled.contains(&item.id));
                let expired = current.prune_expired(now.utc);
                if current.is_empty() {
                    self.sessions.remove(key);
                    return match expired {
                        Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                        None => WakeStep::only(WakeAction::Done),
                    };
                }
                if give_up_remaining {
                    let Some(removed) = self.sessions.remove(key) else {
                        return WakeStep::only(WakeAction::Done);
                    };
                    return WakeStep {
                        action: WakeAction::GiveUp(removed.into_batch()),
                        expired,
                    };
                }
                self.schedule_retry(key, attempt, now, expired)
            }
            WakeLoadEnd::FailedForNow => {
                let expired = current.prune_expired(now.utc);
                if current.is_empty() {
                    self.sessions.remove(key);
                    return match expired {
                        Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                        None => WakeStep::only(WakeAction::Done),
                    };
                }
                self.schedule_retry(key, attempt, now, expired)
            }
        }
    }

    /// Evaluates `key` when its retry clock reaches `now` (or after a wakeup signal).
    pub fn on_time_reached(&mut self, key: &Key, now: WakeClockReading) -> WakeStep<Id> {
        let Some(entry) = self.sessions.get_mut(key) else {
            return WakeStep::only(WakeAction::Done);
        };
        let expired = entry.prune_expired(now.utc);
        if entry.is_empty() {
            self.sessions.remove(key);
            return match expired {
                Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                None => WakeStep::only(WakeAction::Done),
            };
        }
        match entry.phase {
            WakePhase::Loading { attempt } => WakeStep {
                action: WakeAction::Load { attempt },
                expired,
            },
            WakePhase::Waiting { until, attempt } => {
                if now.monotonic >= until {
                    let next = attempt.saturating_add(1);
                    entry.phase = WakePhase::Loading { attempt: next };
                    WakeStep {
                        action: WakeAction::Load { attempt: next },
                        expired,
                    }
                } else {
                    WakeStep {
                        action: WakeAction::Wait { until, attempt },
                        expired,
                    }
                }
            }
        }
    }

    /// Ends `key`'s wake because the session closed or archived.
    pub fn on_closed(&mut self, key: &Key) -> WakeAction<Id> {
        self.sessions.remove(key).map_or(WakeAction::Done, |entry| {
            WakeAction::GiveUp(entry.into_batch())
        })
    }

    /// Ends `key`'s wake because the Host is stopping. Unread notices remain in Central.
    pub fn on_stopped(&mut self, key: &Key) -> Option<NoticeBatch<Id>> {
        self.sessions.remove(key).map(SessionWake::into_batch)
    }

    fn schedule_retry(
        &mut self,
        key: &Key,
        attempt: u32,
        now: WakeClockReading,
        expired: Option<NoticeBatch<Id>>,
    ) -> WakeStep<Id> {
        let Some(entry) = self.sessions.get_mut(key) else {
            return WakeStep {
                action: WakeAction::Done,
                expired,
            };
        };
        let Some(latest_deadline) = entry.latest_deadline_utc() else {
            self.sessions.remove(key);
            return match expired {
                Some(batch) => WakeStep::only(WakeAction::Expired(batch)),
                None => WakeStep::only(WakeAction::Done),
            };
        };
        let remaining_utc = now.utc.remaining_until(latest_deadline);
        if remaining_utc.is_zero() {
            let final_expired = entry.prune_expired(now.utc);
            self.sessions.remove(key);
            let combined = match (expired, final_expired) {
                (Some(first), Some(second)) => first.merge(second),
                (Some(batch), None) | (None, Some(batch)) => batch,
                (None, None) => return WakeStep::only(WakeAction::Done),
            };
            return WakeStep::only(WakeAction::Expired(combined));
        }
        let delay = wake_backoff_for_attempt(attempt).min(remaining_utc);
        let until = now.monotonic.after(delay);
        entry.phase = WakePhase::Waiting { until, attempt };
        WakeStep {
            action: WakeAction::Wait { until, attempt },
            expired,
        }
    }
}

#[cfg(test)]
#[path = "approval_notice_wake_test.rs"]
mod tests;
