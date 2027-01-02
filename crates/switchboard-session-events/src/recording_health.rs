//! Whether the session log's recording keeps up (D41, R48), and the one rule that turns it
//! into a new turn's admission. The writer owns one [`HealthState`] and reports each force's
//! start and outcome to it; session owners ask through the writer.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use router_clock::ClockInstant;
use switchboard_session_log::{SessionLogKey, SessionLogTrouble};

/// A file-wide stall includes the transaction, busy retries, reconciliation and live publication.
pub const FORCE_STALL_ALLOWANCE: Duration = Duration::from_secs(3);
/// While recording is behind because the file was busy, the writer checks this often, on the
/// injected clock, whether a save could take the lock again; an idle Router recovers without
/// waiting for some other save.
pub const BUSY_RECOVERY_PROBE_INTERVAL: Duration = Duration::from_millis(50);

/// How old unforced work may get before recording shows as behind (A14: a measured budget,
/// not a promise; this default stands until A12/A14 measure the real Router).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingBudget {
    pub behind_after: Duration,
}

impl Default for RecordingBudget {
    fn default() -> Self {
        Self {
            behind_after: Duration::from_secs(1),
        }
    }
}

/// Whether a session's recording is keeping up (D41, R48).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordingHealth {
    Current,
    Behind(RecordingBehindReason),
}

impl RecordingHealth {
    #[must_use]
    pub const fn is_behind(self) -> bool {
        matches!(self, Self::Behind(_))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordingBehindReason {
    /// Startup repair has not finished.
    Recovering,
    /// Work the session handed the writer, not yet answered, is older than the budget. Once
    /// that work is answered the session is no longer overdue.
    Overdue,
    /// The store stayed busy past the bounded retry (A19).
    Busy,
    /// A forced save has been in flight longer than A19's allowance and has not ended.
    Stalled,
    /// The disk or the file's cap is full.
    Full,
    /// The file is damaged or is not a database.
    Damaged,
    /// Any other failure of the file.
    Unavailable,
}

/// Why a session's recording is behind, and for how long.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingBehind {
    pub reason: RecordingBehindReason,
    /// `None` during startup repair, which has no session of its own to measure.
    pub behind_for: Option<Duration>,
}

impl From<SessionLogTrouble> for RecordingBehindReason {
    fn from(trouble: SessionLogTrouble) -> Self {
        match trouble {
            SessionLogTrouble::Busy => Self::Busy,
            SessionLogTrouble::Full => Self::Full,
            SessionLogTrouble::Damaged => Self::Damaged,
            SessionLogTrouble::Io => Self::Unavailable,
        }
    }
}

/// Whether a session may start a new turn now, as its recording health decides (R48, D41).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NewTurnAdmission {
    Admitted,
    /// Recording is behind: no new turn reaches the agent; a running turn finishes and a stop
    /// is never held by this.
    RefusedWhileBehind(RecordingBehindReason),
}

impl From<RecordingHealth> for NewTurnAdmission {
    fn from(health: RecordingHealth) -> Self {
        match health {
            RecordingHealth::Current => Self::Admitted,
            RecordingHealth::Behind(reason) => Self::RefusedWhileBehind(reason),
        }
    }
}

/// A retry and its original reservation carry the same queue time. Only
/// outstanding work can keep a session behind after a request fails alone.
#[derive(Default)]
struct UnansweredWork {
    count: usize,
    trouble: Option<RecordingBehindReason>,
}

/// The writer's record of how its forces are going, and of the work each session has handed
/// it that is not yet answered.
#[derive(Default)]
pub(crate) struct HealthState {
    store_trouble: Option<RecordingBehindReason>,
    /// Sessions whose waiting prompts this start could not pause (T-0077). Nothing takes one out
    /// while this Router runs: a later save in the session says nothing about the pause, and a
    /// turn there would let a prompt of the earlier run start by itself.
    held_until_restart: BTreeSet<SessionLogKey>,
    /// When the first save that met `store_trouble` began.
    store_trouble_since: Option<ClockInstant>,
    /// Each session's work in the writer, queued or in a force, not yet answered: how many
    /// requests carry work whose oldest change was taken at each instant. Answered work, saved
    /// or not, leaves it; a session with none here has nothing unsaved for `Overdue` to wait on.
    unanswered_work: BTreeMap<SessionLogKey, BTreeMap<ClockInstant, UnansweredWork>>,
    /// When the force in flight now began; `None` between forces. Time spent waiting in the
    /// queue before it is `Overdue`'s, measured against the recording budget.
    force_in_flight_since: Option<ClockInstant>,
}

impl HealthState {
    /// All sessions share the force in flight, including those outside its group.
    pub(crate) fn force_is_stalled(&self, now: ClockInstant) -> bool {
        self.force_in_flight_since
            .is_some_and(|since| now.saturating_duration_since(since) > FORCE_STALL_ALLOWANCE)
    }

    /// A ready log's health for `session` at `now`: the file's trouble first, then a hold from
    /// the start, then a force stalled past A19's allowance, then the session's own failed work
    /// or age limit.
    pub(crate) fn of_session(
        &self,
        session: &SessionLogKey,
        now: ClockInstant,
        budget: RecordingBudget,
    ) -> RecordingHealth {
        self.behind(session, now, budget)
            .map_or(RecordingHealth::Current, |behind| {
                RecordingHealth::Behind(behind.reason)
            })
    }

    pub(crate) fn behind(
        &self,
        session: &SessionLogKey,
        now: ClockInstant,
        budget: RecordingBudget,
    ) -> Option<RecordingBehind> {
        let behind = |reason, since: Option<ClockInstant>| {
            Some(RecordingBehind {
                reason,
                behind_for: since.map(|since| now.saturating_duration_since(since)),
            })
        };
        if let Some(trouble) = self.store_trouble {
            return behind(trouble, self.store_trouble_since);
        }
        if self.held_until_restart.contains(session) {
            return behind(RecordingBehindReason::Damaged, None);
        }
        if self.force_is_stalled(now) {
            return behind(RecordingBehindReason::Stalled, self.force_in_flight_since);
        }
        let work = self.unanswered_work.get(session)?;
        if let Some((since, reason)) = work
            .iter()
            .find_map(|(since, entry)| entry.trouble.map(|reason| (*since, reason)))
        {
            return behind(reason, Some(since));
        }
        let oldest = *work.keys().next()?;
        if now.saturating_duration_since(oldest) > budget.behind_after {
            return behind(RecordingBehindReason::Overdue, Some(oldest));
        }
        None
    }

    /// Holds `sessions` back from new turns for as long as this Router runs.
    pub(crate) fn hold_until_restart(&mut self, sessions: &BTreeSet<SessionLogKey>) {
        self.held_until_restart.extend(sessions.iter().cloned());
    }

    /// Every save handed to the writer is answered and no force is in flight.
    pub(crate) fn is_idle(&self) -> bool {
        self.unanswered_work.is_empty() && self.force_in_flight_since.is_none()
    }

    /// `session` handed the writer work whose oldest change was taken at `oldest_change_at`.
    pub(crate) fn work_queued(&mut self, session: &SessionLogKey, oldest_change_at: ClockInstant) {
        self.unanswered_work
            .entry(session.clone())
            .or_default()
            .entry(oldest_change_at)
            .or_default()
            .count += 1;
    }

    /// A failed force only explains the work still awaiting a retry. A
    /// completed direct request has no remaining reservation to hold open.
    pub(crate) fn retry_cause(
        &mut self,
        session: &SessionLogKey,
        queued_at: ClockInstant,
        cause: RecordingBehindReason,
    ) {
        if let Some(work) = self.unanswered_work.get_mut(session)
            && let Some(entry) = work.get_mut(&queued_at)
        {
            entry.trouble = Some(cause);
        }
    }

    /// That work was answered, saved or not, or never reached the queue.
    pub(crate) fn work_answered(
        &mut self,
        session: &SessionLogKey,
        oldest_change_at: ClockInstant,
    ) {
        let Some(work) = self.unanswered_work.get_mut(session) else {
            return;
        };
        if let Some(entry) = work.get_mut(&oldest_change_at) {
            entry.count = entry.count.saturating_sub(1);
            if entry.count == 0 {
                work.remove(&oldest_change_at);
            }
        }
        if work.is_empty() {
            self.unanswered_work.remove(session);
        }
    }

    /// A group's force begins at `began`.
    pub(crate) fn force_started(&mut self, began: ClockInstant) {
        self.force_in_flight_since = Some(began);
    }

    pub(crate) fn force_finished(&mut self) {
        self.force_in_flight_since = None;
    }

    /// Busy and Full affect the whole file. Other failures belong to the
    /// request that failed on its own, even in a single-request group.
    pub(crate) fn record_force_outcome(
        &mut self,
        began: ClockInstant,
        trouble: Option<RecordingBehindReason>,
    ) -> Option<RecordingBehindReason> {
        match trouble {
            None | Some(RecordingBehindReason::Busy | RecordingBehindReason::Full) => {
                self.store_trouble = trouble;
                self.store_trouble_since = trouble.and(self.store_trouble_since.or(Some(began)));
                None
            }
            cause => cause,
        }
    }

    pub(crate) fn store_trouble(&self) -> Option<RecordingBehindReason> {
        self.store_trouble
    }

    /// The lock probe alone cannot prove there is space for a waiting save.
    pub(crate) fn can_probe(&self) -> bool {
        match self.store_trouble {
            Some(RecordingBehindReason::Busy) => true,
            Some(RecordingBehindReason::Full) => self.is_idle(),
            _ => false,
        }
    }

    pub(crate) fn probe_succeeded(&mut self) {
        // New reservations may have arrived during the lock attempt.
        if self.can_probe() {
            self.store_trouble = None;
            self.store_trouble_since = None;
        }
    }
}
