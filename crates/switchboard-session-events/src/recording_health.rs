//! Whether the session log's recording keeps up (D41, R48), and the one rule that turns it
//! into a new turn's admission. The writer owns one [`HealthState`] and reports each force's
//! start and outcome to it; session owners ask through the writer.

use std::{collections::BTreeSet, time::Duration};

use router_clock::ClockInstant;
use switchboard_session_log::{SessionLogKey, SessionLogTrouble};

/// A forced save in flight longer than this shows recording as behind while it is still
/// stalled, not only once it ends (A19's allowance, unmeasured until A12).
pub(crate) const FORCE_STALL_ALLOWANCE: Duration = Duration::from_millis(250);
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
    /// The session's oldest unforced work is older than the budget.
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

/// The writer's record of how its forces are going.
#[derive(Default)]
pub(crate) struct HealthState {
    store_trouble: Option<RecordingBehindReason>,
    overdue_sessions: BTreeSet<SessionLogKey>,
    /// When the force in flight now began; `None` between forces. Time spent waiting in the
    /// queue before it is `Overdue`'s, measured against the recording budget.
    force_in_flight_since: Option<ClockInstant>,
}

impl HealthState {
    /// A ready log's health for `session` at `now`: the file's trouble first, then a force
    /// stalled past A19's allowance, then the session's own overdue work.
    pub(crate) fn of_session(&self, session: &SessionLogKey, now: ClockInstant) -> RecordingHealth {
        if let Some(trouble) = self.store_trouble {
            return RecordingHealth::Behind(trouble);
        }
        if self
            .force_in_flight_since
            .is_some_and(|since| now.saturating_duration_since(since) > FORCE_STALL_ALLOWANCE)
        {
            return RecordingHealth::Behind(RecordingBehindReason::Stalled);
        }
        if self.overdue_sessions.contains(session) {
            return RecordingHealth::Behind(RecordingBehindReason::Overdue);
        }
        RecordingHealth::Current
    }

    /// A group's force begins at `began`.
    pub(crate) fn force_started(&mut self, began: ClockInstant) {
        self.force_in_flight_since = Some(began);
    }

    /// A group's force ended with `trouble`; `overdue` sessions waited past the budget, and
    /// every other session of the group caught up when the force succeeded.
    pub(crate) fn force_ended<'a>(
        &mut self,
        trouble: Option<RecordingBehindReason>,
        overdue: &BTreeSet<SessionLogKey>,
        group_sessions: impl Iterator<Item = &'a SessionLogKey>,
    ) {
        self.store_trouble = trouble;
        self.force_in_flight_since = None;
        if trouble.is_none() {
            for session in group_sessions {
                if !overdue.contains(session) {
                    self.overdue_sessions.remove(session);
                }
            }
        }
        self.overdue_sessions.extend(overdue.iter().cloned());
    }

    /// Whether the file was busy at the last force; only then does the writer probe it.
    pub(crate) fn is_busy(&self) -> bool {
        self.store_trouble == Some(RecordingBehindReason::Busy)
    }

    /// A probe could take the file's lock again: a busy file is no longer trouble. The writer
    /// probes only while idle, with no group in flight and none waiting, so no session has
    /// unsaved work in it left to be overdue; a session's work that failed while the file was
    /// busy was answered not saved, and its owner's next save is measured afresh.
    pub(crate) fn busy_cleared(&mut self) {
        if self.is_busy() {
            self.store_trouble = None;
            self.overdue_sessions.clear();
        }
    }
}
