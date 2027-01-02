#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The schedule and run-log views (U16): one schedule as Central holds it, and one run as the
//! run log keeps it, whose fields always agree with its state. Neither carries instruction
//! text: lists return these summaries only, and only `show` and `runShow` add the text beside
//! them, for a caller Central allowed to see it.
use super::{
    RunFailureSummary, RunTimeoutSeconds, ScheduleCreatorView, ScheduleEnd, ScheduleLifecycleState,
    ScheduleRunId, StartAttempt, ThreadOwnership,
};
use crate::Timestamp;
use crate::automation_timing::TimingRule;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{AutomationId, MachineId, SessionId, SessionRef};

/// Whether `at` is a mark on the UTC five-minute grid, with nothing past the second.
fn on_grid(at: Timestamp) -> bool {
    at.timestamp()
        .rem_euclid(i64::from(super::SCHEDULE_GRID_SECONDS))
        == 0
        && at.timestamp_subsec_nanos() == 0
}

/// A schedule view's next due time contradicts its life state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ScheduleViewMismatch {
    /// An active schedule always has its next occurrence, on the five-minute grid.
    #[error("an active schedule's nextDueAt must be a mark on the UTC five-minute grid")]
    ActiveWithoutGridDue,
    /// A disabled or finished schedule fires no more, so it has no next occurrence.
    #[error("a disabled or finished schedule has no nextDueAt")]
    StoppedWithDue,
}

/// The fields of a schedule view, before its next due time is checked against its state.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleSummaryParts {
    pub schedule_id: AutomationId,
    pub target: SessionRef,
    pub thread_ownership: ThreadOwnership,
    pub timing: TimingRule,
    pub run_timeout_seconds: RunTimeoutSeconds,
    pub state: ScheduleLifecycleState,
    pub creator: ScheduleCreatorView,
    pub created_at: Timestamp,
    pub anchor_at: Timestamp,
    pub next_due_at: Option<Timestamp>,
    pub ends_at: ScheduleEnd,
    pub updated_at: Timestamp,
}

/// One schedule as Central holds it, without its instruction text. Its next due time always
/// agrees with its state (the schedule machine): an active schedule has its next occurrence,
/// on the UTC five-minute grid; a disabled or finished one has none. One cannot be built or
/// decoded otherwise.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleSummaryView {
    schedule_id: AutomationId,
    target: SessionRef,
    thread_ownership: ThreadOwnership,
    timing: TimingRule,
    run_timeout_seconds: RunTimeoutSeconds,
    state: ScheduleLifecycleState,
    creator: ScheduleCreatorView,
    created_at: Timestamp,
    /// The first five-minute mark at or after creation; every occurrence counts from it.
    anchor_at: Timestamp,
    /// The next occurrence to fire: present, on the grid, exactly when the schedule is active.
    next_due_at: Option<Timestamp>,
    ends_at: ScheduleEnd,
    updated_at: Timestamp,
}

impl TryFrom<ScheduleSummaryParts> for ScheduleSummaryView {
    type Error = ScheduleViewMismatch;
    fn try_from(parts: ScheduleSummaryParts) -> Result<Self, Self::Error> {
        match (parts.state, parts.next_due_at) {
            (ScheduleLifecycleState::Active, Some(due)) if on_grid(due) => {}
            (ScheduleLifecycleState::Active, Some(_) | None) => {
                return Err(ScheduleViewMismatch::ActiveWithoutGridDue);
            }
            (ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished, None) => {}
            (ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished, Some(_)) => {
                return Err(ScheduleViewMismatch::StoppedWithDue);
            }
        }
        Ok(Self {
            schedule_id: parts.schedule_id,
            target: parts.target,
            thread_ownership: parts.thread_ownership,
            timing: parts.timing,
            run_timeout_seconds: parts.run_timeout_seconds,
            state: parts.state,
            creator: parts.creator,
            created_at: parts.created_at,
            anchor_at: parts.anchor_at,
            next_due_at: parts.next_due_at,
            ends_at: parts.ends_at,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for ScheduleSummaryView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = ScheduleSummaryParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

impl ScheduleSummaryView {
    #[must_use]
    pub fn schedule_id(&self) -> &AutomationId {
        &self.schedule_id
    }
    #[must_use]
    pub fn target(&self) -> &SessionRef {
        &self.target
    }
    #[must_use]
    pub fn thread_ownership(&self) -> ThreadOwnership {
        self.thread_ownership
    }
    #[must_use]
    pub fn timing(&self) -> &TimingRule {
        &self.timing
    }
    #[must_use]
    pub fn run_timeout_seconds(&self) -> RunTimeoutSeconds {
        self.run_timeout_seconds
    }
    #[must_use]
    pub fn state(&self) -> ScheduleLifecycleState {
        self.state
    }
    #[must_use]
    pub fn creator(&self) -> &ScheduleCreatorView {
        &self.creator
    }
    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }
    #[must_use]
    pub fn anchor_at(&self) -> Timestamp {
        self.anchor_at
    }
    #[must_use]
    pub fn next_due_at(&self) -> Option<Timestamp> {
        self.next_due_at
    }
    #[must_use]
    pub fn ends_at(&self) -> &ScheduleEnd {
        &self.ends_at
    }
    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }
}

/// Where a run is (the run machine on the schedules page).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleRunStateKind {
    /// Recorded at its mark; not yet sent.
    Due,
    /// The start was sent to the Mac for this try.
    Starting,
    /// The last try could not start; the next one is at the next five-minute mark.
    Retrying,
    /// The session accepted the turn.
    Running,
    Finished,
    /// The timeout passed with no end reported. The session was not stopped.
    TimedOut,
    Failed,
    /// The Mac may have received the offer, but its start was never confirmed.
    StartUnconfirmed,
    Missed,
}

/// Why the Mac could not start a run's turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StartFailureReason {
    MacOffline,
    SessionBusy,
    InternalFault,
    SessionBlocked,
    SessionGone,
}

/// Why a run was recorded as missed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MissedReason {
    SessionClosed,
    CentralBusy,
    MacOffline,
    SessionBusy,
    InternalFault,
    SessionBlocked,
    SessionGone,
    /// The schedule's previous run was still running at this firing (one run at a time).
    PreviousRunStillRunning,
    /// The run was first taken up after its fifteen minutes of tries: too late for any try.
    RetryWindowExpired,
}

/// A run view's fields contradict its state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the run view's {field} contradicts its state")]
pub struct RunViewMismatch {
    pub field: &'static str,
}

/// The fields of a run view, before they are checked against its state.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunSummaryParts {
    pub run_session_id: Option<SessionId>,
    pub run_summary: Option<super::RunSummaryText>,
    pub run_id: ScheduleRunId,
    pub schedule_id: AutomationId,
    pub machine_id: MachineId,
    pub session_id: SessionId,
    pub state: ScheduleRunStateKind,
    pub retry_count: StartAttempt,
    pub due_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub missed_reason: Option<MissedReason>,
    pub failure_summary: Option<RunFailureSummary>,
    pub updated_at: Timestamp,
}

/// One row of the run log (U16): what ran, where, when, and how it ended, without the
/// instruction it froze. Its fields always agree with its state; one cannot be built or
/// decoded otherwise.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunSummaryView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_summary: Option<super::RunSummaryText>,
    run_id: ScheduleRunId,
    schedule_id: AutomationId,
    machine_id: MachineId,
    session_id: SessionId,
    state: ScheduleRunStateKind,
    retry_count: StartAttempt,
    due_at: Timestamp,
    /// When the session accepted the turn: present exactly when it did.
    started_at: Option<Timestamp>,
    /// When the run ended (finished, timed out, failed or missed): present exactly then.
    finished_at: Option<Timestamp>,
    /// Present exactly for a missed run.
    missed_reason: Option<MissedReason>,
    /// Present exactly for a failed run.
    failure_summary: Option<RunFailureSummary>,
    updated_at: Timestamp,
}

/// Which optional fields a state carries: started, ended, missed reason, failure summary.
fn fields_for(state: ScheduleRunStateKind) -> [bool; 4] {
    match state {
        ScheduleRunStateKind::Due
        | ScheduleRunStateKind::Starting
        | ScheduleRunStateKind::Retrying => [false, false, false, false],
        ScheduleRunStateKind::Running => [true, false, false, false],
        ScheduleRunStateKind::Finished | ScheduleRunStateKind::TimedOut => {
            [true, true, false, false]
        }
        ScheduleRunStateKind::Failed => [true, true, false, true],
        ScheduleRunStateKind::Missed => [false, true, true, false],
        ScheduleRunStateKind::StartUnconfirmed => [false, true, false, false],
    }
}

impl TryFrom<ScheduleRunSummaryParts> for ScheduleRunSummaryView {
    type Error = RunViewMismatch;
    fn try_from(parts: ScheduleRunSummaryParts) -> Result<Self, Self::Error> {
        let mismatch = |field| Err(RunViewMismatch { field });
        if parts.run_summary.is_some() && parts.state != ScheduleRunStateKind::Finished
            || parts.run_session_id.is_some()
                && !matches!(
                    parts.state,
                    ScheduleRunStateKind::Finished | ScheduleRunStateKind::Failed
                )
        {
            return mismatch("runSummary");
        }
        let present = [
            parts.started_at.is_some(),
            parts.finished_at.is_some(),
            parts.missed_reason.is_some(),
            parts.failure_summary.is_some(),
        ];
        let expected = fields_for(parts.state);
        for (field, (has, needs)) in ["startedAt", "finishedAt", "missedReason", "failureSummary"]
            .into_iter()
            .zip(present.into_iter().zip(expected))
        {
            if has != needs {
                return mismatch(field);
            }
        }
        // A due run has made no try yet; a retrying one is waiting for a retry, 1 to 3.
        let retries_agree = match parts.state {
            ScheduleRunStateKind::Due => parts.retry_count == StartAttempt::AT_MARK,
            ScheduleRunStateKind::Retrying => parts.retry_count > StartAttempt::AT_MARK,
            ScheduleRunStateKind::Starting
            | ScheduleRunStateKind::Running
            | ScheduleRunStateKind::Finished
            | ScheduleRunStateKind::TimedOut
            | ScheduleRunStateKind::Failed
            | ScheduleRunStateKind::Missed
            | ScheduleRunStateKind::StartUnconfirmed => true,
        };
        if !retries_agree {
            return mismatch("retryCount");
        }
        // Every occurrence a run is recorded for is a mark on the UTC five-minute grid.
        if !on_grid(parts.due_at) {
            return mismatch("dueAt");
        }
        if parts
            .started_at
            .is_some_and(|started| started < parts.due_at)
        {
            return mismatch("startedAt");
        }
        let earliest_end = parts.started_at.unwrap_or(parts.due_at);
        if parts.finished_at.is_some_and(|ended| ended < earliest_end) {
            return mismatch("finishedAt");
        }
        let latest = parts.finished_at.unwrap_or(earliest_end);
        if parts.updated_at < latest {
            return mismatch("updatedAt");
        }
        Ok(Self {
            run_id: parts.run_id,
            run_session_id: parts.run_session_id,
            run_summary: parts.run_summary,
            schedule_id: parts.schedule_id,
            machine_id: parts.machine_id,
            session_id: parts.session_id,
            state: parts.state,
            retry_count: parts.retry_count,
            due_at: parts.due_at,
            started_at: parts.started_at,
            finished_at: parts.finished_at,
            missed_reason: parts.missed_reason,
            failure_summary: parts.failure_summary,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for ScheduleRunSummaryView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = ScheduleRunSummaryParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

impl ScheduleRunSummaryView {
    pub fn run_session_id(&self) -> Option<&SessionId> {
        self.run_session_id.as_ref()
    }
    pub fn run_summary(&self) -> Option<&super::RunSummaryText> {
        self.run_summary.as_ref()
    }
    pub fn omit_session_details(&mut self) {
        self.run_summary = None;
        self.run_session_id = None;
    }
    #[must_use]
    pub fn run_id(&self) -> &ScheduleRunId {
        &self.run_id
    }
    #[must_use]
    pub fn schedule_id(&self) -> &AutomationId {
        &self.schedule_id
    }
    #[must_use]
    pub fn machine_id(&self) -> &MachineId {
        &self.machine_id
    }
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    #[must_use]
    pub fn state(&self) -> ScheduleRunStateKind {
        self.state
    }
    #[must_use]
    pub fn retry_count(&self) -> StartAttempt {
        self.retry_count
    }
    #[must_use]
    pub fn due_at(&self) -> Timestamp {
        self.due_at
    }
    #[must_use]
    pub fn started_at(&self) -> Option<Timestamp> {
        self.started_at
    }
    #[must_use]
    pub fn finished_at(&self) -> Option<Timestamp> {
        self.finished_at
    }
    #[must_use]
    pub fn missed_reason(&self) -> Option<MissedReason> {
        self.missed_reason
    }
    #[must_use]
    pub fn failure_summary(&self) -> Option<&RunFailureSummary> {
        self.failure_summary.as_ref()
    }
    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    /// Replaces `missed_reason` when present; preserves presence and all view invariants.
    #[must_use]
    pub fn map_missed_reason(mut self, map: impl FnOnce(MissedReason) -> MissedReason) -> Self {
        self.missed_reason = self.missed_reason.map(map);
        self
    }
}
