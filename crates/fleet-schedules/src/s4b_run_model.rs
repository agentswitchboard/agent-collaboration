#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! One schedule run as the run log keeps it: what was sent, where, when it was due, how many
//! retries it used, and how it ended. Stored values decode strictly.
use crate::s4b_schedule_model::{RunTimeoutSeconds, ScheduleRecord, ScheduleRefusal};
use central_engine_model::{
    EngineTime, next_five_minute_mark, on_five_minute_grid, supported_time,
};
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};
use workspace_ids::{AutomationId, SessionRef};
use workspace_model::PostText;

/// One run of one schedule, minted by Central as a UUIDv7.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ScheduleRunId(String);

impl TryFrom<String> for ScheduleRunId {
    type Error = ScheduleRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let parsed = Uuid::parse_str(&value).map_err(|_| ScheduleRefusal::invalid("runId"))?;
        if parsed.get_version_num() != 7
            || parsed.get_variant() != Variant::RFC4122
            || parsed.hyphenated().to_string() != value
        {
            return Err(ScheduleRefusal::invalid("runId"));
        }
        Ok(Self(value))
    }
}

impl From<ScheduleRunId> for String {
    fn from(value: ScheduleRunId) -> Self {
        value.0
    }
}

impl ScheduleRunId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why the Mac could not start a run's turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartFailureReason {
    CentralBusy,
    MacOffline,
    SessionBusy,
    InternalFault,
    SessionBlocked,
    SessionGone,
}

/// Why a run was recorded as missed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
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
    /// The run was first taken up after its fifteen minutes of tries, with its Mac connected:
    /// too late for any try (owner, 19 November: "Fifteen minutes in all").
    RetryWindowExpired,
}

impl From<StartFailureReason> for MissedReason {
    fn from(reason: StartFailureReason) -> Self {
        match reason {
            StartFailureReason::CentralBusy => Self::CentralBusy,
            StartFailureReason::MacOffline => Self::MacOffline,
            StartFailureReason::SessionBusy => Self::SessionBusy,
            StartFailureReason::InternalFault => Self::InternalFault,
            StartFailureReason::SessionBlocked => Self::SessionBlocked,
            StartFailureReason::SessionGone => Self::SessionGone,
        }
    }
}

/// Which try at starting a run this is: 0 at its first try, then 1 to 3 at the three five-minute
/// marks after it (owner, 19 November). Also counts the retries a run has used.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct StartAttempt(u8);

impl StartAttempt {
    /// The first try, at the run's own mark or when a late run was recorded.
    pub const AT_MARK: Self = Self(0);
    /// The last of the three retries.
    pub const LAST: Self = Self(3);

    /// The retry after this one, or `None` when the three retries are used up.
    #[must_use]
    pub fn next(self) -> Option<Self> {
        (self < Self::LAST).then_some(Self(self.0 + 1))
    }

    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }
}

/// The first try's mark and the three retries span fifteen minutes; the last retry is at its end.
pub const RETRY_WINDOW_SECONDS: i64 = 900;

/// The inclusive end of a run's scheduled tries: its first try's mark plus fifteen minutes. No
/// retry is ever scheduled after it; the last one is at it.
#[must_use]
pub fn retry_window_end(first_try_mark: EngineTime) -> Option<EngineTime> {
    first_try_mark.checked_add_signed(chrono::Duration::seconds(RETRY_WINDOW_SECONDS))
}

/// How late the Engine may take up a try and still count it as the try at its mark: the due
/// batch look-ahead (50 seconds), which covers one batch spacing (30 seconds) plus the time to
/// load the run before its transition, and stays under a minute.
pub const RETRY_TAKEUP_GRACE: chrono::Duration =
    central_engine_model::DueBatchPolicy::DEFAULT.look_ahead;

/// The latest `now` at which a try may still be sent: the end of the scheduled tries plus the
/// take-up grace (the first try's mark plus 15m50s). The Engine reads `now` after its alarm fires
/// and the run loads, so the third retry reaches the machine a little after its mark; it is still
/// that retry. A try taken up later is missed and never sent.
#[must_use]
pub fn retry_takeup_deadline(first_try_mark: EngineTime) -> Option<EngineTime> {
    retry_window_end(first_try_mark)?.checked_add_signed(RETRY_TAKEUP_GRACE)
}

/// A committed start waits one minute for an outcome before recovering that same try.
pub const STARTING_RECOVERY_TIMEOUT: chrono::TimeDelta = chrono::TimeDelta::seconds(60);

/// Recover inside the take-up window and wake once just past it to record a miss.
pub(crate) fn starting_recovery_due(run: &ScheduleRunRecord) -> Option<EngineTime> {
    let closes = run
        .takeup_deadline()?
        .checked_add_signed(chrono::TimeDelta::milliseconds(1))?;
    run.updated_at
        .checked_add_signed(STARTING_RECOVERY_TIMEOUT)
        .map(|next| next.min(closes))
}

/// Which of the three retries the five-minute `mark` is for a run whose tries count from
/// `first_try_mark`: its distance from there in five-minute steps. `None` when the mark is off
/// the grid, at or before the first try's mark, or more than fifteen minutes after it.
#[must_use]
pub fn retry_at_mark(first_try_mark: EngineTime, mark: EngineTime) -> Option<StartAttempt> {
    let seconds = mark.signed_duration_since(first_try_mark).num_seconds();
    let grid = i64::from(crate::s4b_schedule_model::GRID_SECONDS);
    if !on_five_minute_grid(mark) || seconds <= 0 || seconds > RETRY_WINDOW_SECONDS {
        return None;
    }
    u8::try_from(seconds.checked_div(grid)?)
        .ok()
        .and_then(|index| StartAttempt::try_from(index).ok())
}

impl TryFrom<u8> for StartAttempt {
    type Error = ScheduleRefusal;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value <= Self::LAST.0 {
            Ok(Self(value))
        } else {
            Err(ScheduleRefusal::invalid("attempt"))
        }
    }
}

impl From<StartAttempt> for u8 {
    fn from(value: StartAttempt) -> Self {
        value.0
    }
}

/// What the Router reported when a run's turn failed: 1 to 4096 UTF-8 bytes, refused rather
/// than cut when longer, with no control characters other than newline and tab.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RunFailureSummary(String);

impl RunFailureSummary {
    pub const MAX_BYTES: usize = 4_096;

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RunFailureSummary {
    type Error = ScheduleRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let controls = value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'));
        if value.is_empty() || value.len() > Self::MAX_BYTES || controls {
            return Err(ScheduleRefusal::invalid("failure"));
        }
        Ok(Self(value))
    }
}

impl From<RunFailureSummary> for String {
    fn from(value: RunFailureSummary) -> Self {
        value.0
    }
}

/// Where a run is. Written with empty struct variants so a stored state with any field it does
/// not have is refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleRunState {
    /// Recorded at its mark; not yet sent.
    Due {},
    /// The start was sent to the Mac for this try.
    Starting {
        attempt: StartAttempt,
    },
    /// The last try could not start; the next one is at `next_retry_at`.
    Retrying {
        retries_used: StartAttempt,
        next_retry_at: EngineTime,
        last_reason: StartFailureReason,
    },
    /// The session accepted the turn.
    Running {
        started_at: EngineTime,
        timeout_at: EngineTime,
    },
    Finished {
        started_at: EngineTime,
        finished_at: EngineTime,
    },
    /// The timeout passed with no end reported. The session was not stopped.
    TimedOut {
        started_at: EngineTime,
        timed_out_at: EngineTime,
    },
    Failed {
        started_at: EngineTime,
        finished_at: EngineTime,
        reason: RunFailureSummary,
    },
    StartUnconfirmed {
        expired_at: EngineTime,
    },
    Missed {
        missed_at: EngineTime,
        reason: MissedReason,
    },
}

impl ScheduleRunState {
    /// When the run ended, for an ended run.
    #[must_use]
    pub fn ended_at(&self) -> Option<EngineTime> {
        match self {
            Self::Due {} | Self::Starting { .. } | Self::Retrying { .. } | Self::Running { .. } => {
                None
            }
            Self::Finished { finished_at, .. } | Self::Failed { finished_at, .. } => {
                Some(*finished_at)
            }
            Self::TimedOut { timed_out_at, .. } => Some(*timed_out_at),
            Self::StartUnconfirmed { expired_at } => Some(*expired_at),
            Self::Missed { missed_at, .. } => Some(*missed_at),
        }
    }
}

/// One row of the run log.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "ScheduleRunRecordFields")]
pub struct ScheduleRunRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_session_id: Option<workspace_ids::SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_summary: Option<workspace_model::s4b_schedule_wire::RunSummaryText>,
    pub run_id: ScheduleRunId,
    pub schedule_id: AutomationId,
    /// The instruction as it was when the run was recorded; later edits never reach it.
    pub instruction_text: PostText,
    pub target: SessionRef,
    /// The schedule's timeout when the run was recorded; later edits never reach it.
    pub effective_timeout: RunTimeoutSeconds,
    pub due_at: EngineTime,
    /// How many of the three retries the run has used.
    pub retry_count: StartAttempt,
    pub state: ScheduleRunState,
    pub created_at: EngineTime,
    pub updated_at: EngineTime,
}

/// The stored shape before its cross-field rules are checked.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScheduleRunRecordFields {
    run_session_id: Option<workspace_ids::SessionId>,
    run_summary: Option<workspace_model::s4b_schedule_wire::RunSummaryText>,
    run_id: ScheduleRunId,
    schedule_id: AutomationId,
    instruction_text: PostText,
    target: SessionRef,
    effective_timeout: RunTimeoutSeconds,
    due_at: EngineTime,
    retry_count: StartAttempt,
    state: ScheduleRunState,
    created_at: EngineTime,
    updated_at: EngineTime,
}

impl TryFrom<ScheduleRunRecordFields> for ScheduleRunRecord {
    type Error = ScheduleRefusal;
    fn try_from(fields: ScheduleRunRecordFields) -> Result<Self, Self::Error> {
        let record = Self {
            run_id: fields.run_id,
            run_session_id: fields.run_session_id,
            run_summary: fields.run_summary,
            schedule_id: fields.schedule_id,
            instruction_text: fields.instruction_text,
            target: fields.target,
            effective_timeout: fields.effective_timeout,
            due_at: fields.due_at,
            retry_count: fields.retry_count,
            state: fields.state,
            created_at: fields.created_at,
            updated_at: fields.updated_at,
        };
        record.check()?;
        Ok(record)
    }
}

impl ScheduleRunRecord {
    /// A run of `schedule` for its occurrence `due_at`, recorded at `now` in `state`, with the
    /// schedule's instruction and timeout frozen onto it.
    #[must_use]
    pub(crate) fn recorded(
        run_id: ScheduleRunId,
        schedule: &ScheduleRecord,
        due_at: EngineTime,
        state: ScheduleRunState,
        now: EngineTime,
    ) -> Self {
        Self {
            run_id,
            run_session_id: None,
            run_summary: None,
            schedule_id: schedule.schedule_id.clone(),
            instruction_text: schedule.instruction.clone(),
            target: schedule.target.clone(),
            effective_timeout: schedule.run_timeout,
            due_at,
            retry_count: StartAttempt::AT_MARK,
            state,
            created_at: now,
            updated_at: now,
        }
    }

    /// The mark the run's tries count from: its own, or for a run Central recorded late the last
    /// five-minute mark that had passed by then. So a run that catches up after downtime gets the
    /// fifteen minutes of tries every run gets, and `due_at` stays the mark it was missed at.
    #[must_use]
    pub(crate) fn first_try_mark(&self) -> Option<EngineTime> {
        next_five_minute_mark(self.created_at)
            .ok()?
            .checked_sub_signed(chrono::Duration::seconds(i64::from(
                crate::s4b_schedule_model::GRID_SECONDS,
            )))
            .map(|recorded_at_mark| recorded_at_mark.max(self.due_at))
    }

    /// The latest `now` at which a try of this run may still be sent.
    #[must_use]
    pub(crate) fn takeup_deadline(&self) -> Option<EngineTime> {
        retry_takeup_deadline(self.first_try_mark()?)
    }

    /// The rules every stored run keeps; the run machine never writes a record that breaks one.
    pub(crate) fn check(&self) -> Result<(), ScheduleRefusal> {
        if self.run_summary.is_some() && !matches!(self.state, ScheduleRunState::Finished { .. })
            || self.run_session_id.is_some()
                && !matches!(
                    self.state,
                    ScheduleRunState::Finished { .. } | ScheduleRunState::Failed { .. }
                )
        {
            return Err(ScheduleRefusal::invalid("runSummary"));
        }
        let invalid = |field| Err(ScheduleRefusal::invalid(field));
        for (field, time) in [
            ("dueAt", self.due_at),
            ("createdAt", self.created_at),
            ("updatedAt", self.updated_at),
        ] {
            if !supported_time(time) {
                return Err(ScheduleRefusal::out_of_range(field));
            }
        }
        if !on_five_minute_grid(self.due_at) {
            return invalid("dueAt");
        }
        if self.updated_at < self.created_at {
            return invalid("updatedAt");
        }
        let timeout = self.effective_timeout.duration();
        let consistent = match &self.state {
            ScheduleRunState::Due {} => self.retry_count == StartAttempt::AT_MARK,
            ScheduleRunState::Starting { attempt } => self.retry_count == *attempt,
            ScheduleRunState::Retrying {
                retries_used,
                next_retry_at,
                ..
            } => {
                // The retry is the one its mark stands for, never after the run's fifteen minutes.
                // Releases up to 0.1.256 counted a late run's retries from `due_at` too.
                self.retry_count == *retries_used
                    && *next_retry_at > self.created_at
                    && [self.first_try_mark(), Some(self.due_at)]
                        .into_iter()
                        .flatten()
                        .any(|from| retry_at_mark(from, *next_retry_at) == Some(*retries_used))
            }
            ScheduleRunState::Running {
                started_at,
                timeout_at,
            } => {
                *started_at >= self.due_at
                    && started_at.checked_add_signed(timeout) == Some(*timeout_at)
            }
            ScheduleRunState::Finished {
                started_at,
                finished_at,
            }
            | ScheduleRunState::Failed {
                started_at,
                finished_at,
                ..
            } => *started_at >= self.due_at && finished_at >= started_at,
            ScheduleRunState::TimedOut {
                started_at,
                timed_out_at,
            } => {
                *started_at >= self.due_at
                    && started_at
                        .checked_add_signed(timeout)
                        .is_some_and(|timeout_at| *timed_out_at >= timeout_at)
            }
            // Releases up to 0.1.256 counted from `due_at`, and started no run recorded after that
            // deadline.
            ScheduleRunState::StartUnconfirmed { expired_at } => {
                supported_time(*expired_at)
                    && *expired_at <= self.updated_at
                    && retry_takeup_deadline(self.due_at)
                        .filter(|closes| self.created_at <= *closes)
                        .or_else(|| self.takeup_deadline())
                        .is_some_and(|closes| *expired_at > closes)
            }
            ScheduleRunState::Missed { missed_at, .. } => *missed_at >= self.due_at,
        };
        if consistent { Ok(()) } else { invalid("state") }
    }
}

#[cfg(test)]
#[path = "s4b_run_model_test.rs"]
mod tests;
