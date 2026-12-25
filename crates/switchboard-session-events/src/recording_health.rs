//! Whether the session log's recording keeps up (D41, R48), and the one rule that turns it
//! into a new turn's admission. The writer owns one [`HealthState`] and reports each force's
//! start and outcome to it; session owners ask through the writer.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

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

/// The writer's record of how its forces are going, and of the work each session has handed
/// it that is not yet answered.
#[derive(Default)]
pub(crate) struct HealthState {
    store_trouble: Option<RecordingBehindReason>,
    damaged_sessions: BTreeMap<SessionLogKey, RecordingBehindReason>,
    /// A later save cannot prove that startup paused a previous run’s queued prompts.
    startup_damage: BTreeSet<SessionLogKey>,
    /// Each session's work in the writer, queued or in a force, not yet answered: how many
    /// requests carry work whose oldest change was taken at each instant. Answered work, saved
    /// or not, leaves it; a session with none here has nothing unsaved for `Overdue` to wait on.
    unanswered_work: BTreeMap<SessionLogKey, BTreeMap<ClockInstant, usize>>,
    /// When the force in flight now began; `None` between forces. Time spent waiting in the
    /// queue before it is `Overdue`'s, measured against the recording budget.
    force_in_flight_since: Option<ClockInstant>,
}

impl HealthState {
    /// A ready log's health for `session` at `now`: the file's trouble first, then a force
    /// stalled past A19's allowance, then the session's own unanswered work older than
    /// `budget`.
    pub(crate) fn of_session(
        &self,
        session: &SessionLogKey,
        now: ClockInstant,
        budget: RecordingBudget,
    ) -> RecordingHealth {
        if let Some(trouble) = self.store_trouble {
            return RecordingHealth::Behind(trouble);
        }
        if let Some(reason) = self.damaged_sessions.get(session) {
            return RecordingHealth::Behind(*reason);
        }
        if self
            .force_in_flight_since
            .is_some_and(|since| now.saturating_duration_since(since) > FORCE_STALL_ALLOWANCE)
        {
            return RecordingHealth::Behind(RecordingBehindReason::Stalled);
        }
        let oldest_unanswered = self
            .unanswered_work
            .get(session)
            .and_then(|work| work.keys().next());
        if oldest_unanswered
            .is_some_and(|oldest| now.saturating_duration_since(*oldest) > budget.behind_after)
        {
            return RecordingHealth::Behind(RecordingBehindReason::Overdue);
        }
        RecordingHealth::Current
    }

    /// Every save handed to the writer is answered and no force is in flight.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn is_idle(&self) -> bool {
        self.unanswered_work.is_empty() && self.force_in_flight_since.is_none()
    }

    /// `session` handed the writer work whose oldest change was taken at `oldest_change_at`.
    pub(crate) fn work_queued(&mut self, session: &SessionLogKey, oldest_change_at: ClockInstant) {
        *self
            .unanswered_work
            .entry(session.clone())
            .or_default()
            .entry(oldest_change_at)
            .or_default() += 1;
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
        if let Some(count) = work.get_mut(&oldest_change_at) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                work.remove(&oldest_change_at);
            }
        }
        if work.is_empty() {
            self.unanswered_work.remove(session);
        }
    }

    pub(crate) fn startup_failed_for(&mut self, session: &SessionLogKey) {
        self.startup_damage.insert(session.clone());
        self.session_damaged(session);
    }

    pub(crate) fn session_damaged(&mut self, session: &SessionLogKey) {
        let reason = RecordingBehindReason::Damaged;
        if self
            .damaged_sessions
            .insert(session.clone(), reason)
            .is_none()
        {
            tracing::warn!(target: "session_access", session_id = session_id(session), ?reason, "session recording damaged");
        }
    }

    pub(crate) fn events_saved(&mut self, session: &SessionLogKey) {
        if self.startup_damage.contains(session) {
            return;
        }
        if let Some(reason) = self.damaged_sessions.remove(session) {
            tracing::info!(target: "session_access", session_id = session_id(session), ?reason, "session recording recovered");
        }
    }

    /// A group's force begins at `began`.
    pub(crate) fn force_started(&mut self, began: ClockInstant) {
        self.force_in_flight_since = Some(began);
    }

    /// A group's force ended with `trouble`.
    pub(crate) fn force_ended(&mut self, trouble: Option<RecordingBehindReason>) {
        self.store_trouble = trouble;
        self.force_in_flight_since = None;
    }

    /// Whether the file was busy at the last force; only then does the writer probe it.
    pub(crate) fn is_busy(&self) -> bool {
        self.store_trouble == Some(RecordingBehindReason::Busy)
    }

    /// A probe could take the file's lock again: a busy file is no longer trouble.
    pub(crate) fn busy_cleared(&mut self) {
        if self.is_busy() {
            self.store_trouble = None;
        }
    }
}

pub(crate) fn session_id(session: &SessionLogKey) -> &str {
    session
        .hub_session()
        .map_or_else(|| session.as_str(), |(_, _, id)| id)
}
