#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b schedule wire (schedules page, 19 and 23 November): every schedule and run-log
//! operation a session or person sends to Central, the schedule and run views it reads, and the
//! closed answers and actionable errors Central returns.
//!
//! The wire carries each request whole; Central's schedule rules alone admit timing (the UTC
//! five-minute grid) and refuse what breaks them, never rounding. A schedule's end is a required
//! input that may be `none`. A schedule running in its own thread owns that thread alone, even
//! while it is disabled. A run is tried at its mark and at the next three five-minute marks,
//! then recorded as missed.
use crate::PostText;
use crate::automation_timing::TimingRule;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{AutomationId, PersonId, SessionRef};

mod schedule_options;
pub use agent_automation::{InstructionId, RevisionId};
pub use schedule_options::InstructionView;
pub use schedule_options::{FreshSessionLaunchConfig, RunSessionMode};
mod schedule_answers;
mod schedule_errors;
mod schedule_run_outcome;
mod schedule_values;
mod schedule_views;
pub use schedule_run_outcome::{RunSummaryText, ScheduleRunOutcome, ScheduleRunReportKind};

pub use agent_automation::{OperationId, RunId as ScheduleRunId};
pub use schedule_answers::{ScheduleAnswer, ScheduleCommandReply, ScheduleResult};
pub use schedule_errors::{
    NextActionMismatch, ScheduleChangeExtent, ScheduleErrorClass, ScheduleErrorCode,
    ScheduleErrorStage, ScheduleFieldName, ScheduleNextAction, ScheduleOperationError,
};
pub use schedule_values::{
    DEFAULT_SCHEDULE_PAGE_LIMIT, MAX_RUN_LIST_PAGE_BYTES, MAX_SCHEDULE_LIST_PAGE_BYTES,
    MAX_SCHEDULE_PAGE_LIMIT, RunFailureSummary, RunTimeoutSeconds, SchedulePageLimit,
    ScheduleWireValueError, StartAttempt,
};
pub use schedule_views::{
    MissedReason, RunViewMismatch, ScheduleRunStateKind, ScheduleRunSummaryParts,
    ScheduleRunSummaryView, ScheduleSummaryParts, ScheduleSummaryView, ScheduleViewMismatch,
    StartFailureReason,
};

/// Every schedule time sits on a UTC mark this many seconds apart; off-grid is refused.
pub const SCHEDULE_GRID_SECONDS: u32 = 300;
/// A run is retried at most this many times, at the next five-minute marks after its own.
pub const SCHEDULE_RUN_RETRIES: u8 = 3;

/// Who asks for a schedule change, as proven by the boundary that received the request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleCaller {
    /// An agent session.
    Session { session: SessionRef },
    /// A signed-in person without owner rights.
    Person { person_id: PersonId },
    /// A signed-in person with owner rights.
    Owner { person_id: PersonId },
}

/// Who made a schedule, as it is recorded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleCreatorView {
    Session { session: SessionRef },
    Person { person_id: PersonId },
}

/// Whether a schedule runs in a thread of its own or sends to an existing session (owner,
/// 23 November). An own thread belongs to its schedule alone, even while it is disabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ThreadOwnership {
    OwnThread,
    ExistingSession,
}

/// Where a schedule is in its life. Only a finished schedule never fires again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleLifecycleState {
    Active,
    Disabled,
    Finished,
}

/// When a schedule ends: required, and `none` means it never ends (owner, 16 November).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleEnd {
    /// An empty struct variant, so `none` with any other field is refused.
    None {},
    /// Inclusive, on the 5-minute grid: an occurrence at `at` still fires; nothing after it does.
    At { at: crate::Timestamp },
}

/// One schedule request as it crosses to Central: the proven caller and the operation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleCommand {
    pub caller: ScheduleCaller,
    pub operation: ScheduleOperation,
}

/// The schedule and run-log operations. Every write names the caller's UUIDv7
/// `operationId`, so a repeat is recognised and answered once.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleOperation {
    CreateInstruction {
        operation_id: OperationId,
        name: PostText,
        body: PostText,
    },
    UpdateInstructionTemplate {
        operation_id: OperationId,
        instruction_id: InstructionId,
        body: PostText,
    },
    ShowInstruction {
        instruction_id: InstructionId,
        revision: Option<u32>,
    },
    ListInstructions {
        after_instruction_id: Option<InstructionId>,
        #[serde(default)]
        limit: SchedulePageLimit,
    },
    ListInstructionRevisions {
        instruction_id: InstructionId,
        after_revision: Option<u32>,
        #[serde(default)]
        limit: SchedulePageLimit,
    },
    Export {
        schedule_id: AutomationId,
    },
    Import {
        operation_id: OperationId,
        target: SessionRef,
        jsonl: String,
    },
    Create {
        operation_id: OperationId,
        target: SessionRef,
        thread_ownership: ThreadOwnership,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        catch_up_on_reconnect: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_session_mode: Option<RunSessionMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fresh_launch: Option<Box<FreshSessionLaunchConfig>>,
        /// On the UTC 5-minute grid (300 seconds): `at` is a 5-minute mark, `seconds` a positive
        /// multiple of 300, cron selects only 5-minute marks. Off-grid is refused, never rounded.
        #[schemars(extend("x-gridSeconds" = 300))]
        timing: TimingRule,
        /// Required: `{"kind":"none"}` for a schedule that never ends, or the last mark it fires.
        ends_at: ScheduleEnd,
        instruction: PostText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instruction_template_id: Option<InstructionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instruction_revision: Option<u32>,
        #[serde(default)]
        run_timeout_seconds: RunTimeoutSeconds,
    },
    List {
        #[serde(default)]
        state: Option<ScheduleLifecycleState>,
        #[serde(default)]
        target: Option<SessionRef>,
        #[serde(default)]
        creator: Option<ScheduleCreatorView>,
        #[serde(default)]
        limit: SchedulePageLimit,
        #[serde(default)]
        after_schedule_id: Option<AutomationId>,
    },
    Show {
        schedule_id: AutomationId,
    },
    /// Later runs use the new instruction; runs already recorded keep the text they froze.
    UpdateInstruction {
        operation_id: OperationId,
        schedule_id: AutomationId,
        instruction: PostText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instruction_template_id: Option<InstructionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instruction_revision: Option<u32>,
    },
    UpdateTiming {
        operation_id: OperationId,
        schedule_id: AutomationId,
        timing: TimingRule,
        ends_at: ScheduleEnd,
    },
    UpdateTimeout {
        operation_id: OperationId,
        schedule_id: AutomationId,
        run_timeout_seconds: RunTimeoutSeconds,
    },
    /// Stops future firings. An own-thread schedule keeps its thread while disabled.
    Disable {
        operation_id: OperationId,
        schedule_id: AutomationId,
    },
    Enable {
        operation_id: OperationId,
        schedule_id: AutomationId,
    },
    /// The run log (U16): what ran where, when, and how it ended.
    RunsList {
        #[serde(default)]
        schedule_id: Option<AutomationId>,
        #[serde(default)]
        state: Option<ScheduleRunStateKind>,
        #[serde(default)]
        limit: SchedulePageLimit,
        #[serde(default)]
        after_run_id: Option<ScheduleRunId>,
    },
    RunShow {
        run_id: ScheduleRunId,
    },
}

/// The kind of a schedule operation, named in its reply's subject.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleOperationKind {
    CreateInstruction,
    UpdateInstructionTemplate,
    ShowInstruction,
    ListInstructions,
    ListInstructionRevisions,
    Export,
    Import,
    Create,
    List,
    Show,
    UpdateInstruction,
    UpdateTiming,
    UpdateTimeout,
    Disable,
    Enable,
    RunsList,
    RunShow,
}

/// What one schedule request is about. Central echoes it whole in the reply, so the link
/// refuses an answer that belongs to another request, or a list page outside the filters or
/// the page the request asked for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRequestSubject {
    pub kind: ScheduleOperationKind,
    pub operation_id: Option<OperationId>,
    /// The schedule the request names; on a run-log list, its schedule filter.
    pub schedule_id: Option<AutomationId>,
    pub run_id: Option<ScheduleRunId>,
    /// A schedule list's filters; present exactly on a schedule list.
    pub list_filter: Option<ScheduleListFilter>,
    /// A run-log list's state filter; present exactly on a run-log list.
    pub run_filter: Option<RunListFilter>,
    /// The page a schedule list or a run-log list asked for; present exactly on those two.
    pub page: Option<ScheduleListPage>,
}

/// The page a list asked for: at most `limit` items, after the cursor it continues from.
/// Echoed in the reply's subject and in the page itself, so a first page is never taken for a
/// continuation, one continuation for another, or a page longer than the caller asked for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "of",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleListPage {
    Schedules {
        limit: SchedulePageLimit,
        after_schedule_id: Option<AutomationId>,
    },
    Runs {
        limit: SchedulePageLimit,
        after_run_id: Option<ScheduleRunId>,
    },
}

/// The filters a schedule list asked for. Every listed schedule must lie inside each one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleListFilter {
    pub state: Option<ScheduleLifecycleState>,
    pub target: Option<SessionRef>,
    pub creator: Option<ScheduleCreatorView>,
}

impl ScheduleListFilter {
    /// Whether `schedule` lies inside every filter the list named.
    #[must_use]
    pub fn admits(&self, schedule: &ScheduleSummaryView) -> bool {
        self.state.is_none_or(|state| state == schedule.state())
            && self
                .target
                .as_ref()
                .is_none_or(|target| target == schedule.target())
            && self
                .creator
                .as_ref()
                .is_none_or(|creator| creator == schedule.creator())
    }
}

/// The state filter a run-log list asked for; its schedule filter is the subject's
/// `scheduleId`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunListFilter {
    pub state: Option<ScheduleRunStateKind>,
}

impl RunListFilter {
    /// Whether `run` lies inside the state filter.
    #[must_use]
    pub fn admits(&self, run: &ScheduleRunSummaryView) -> bool {
        self.state.is_none_or(|state| state == run.state())
    }
}

impl ScheduleOperation {
    #[must_use]
    pub fn kind(&self) -> ScheduleOperationKind {
        match self {
            Self::CreateInstruction { .. } => ScheduleOperationKind::CreateInstruction,
            Self::UpdateInstructionTemplate { .. } => {
                ScheduleOperationKind::UpdateInstructionTemplate
            }
            Self::ShowInstruction { .. } => ScheduleOperationKind::ShowInstruction,
            Self::ListInstructions { .. } => ScheduleOperationKind::ListInstructions,
            Self::ListInstructionRevisions { .. } => {
                ScheduleOperationKind::ListInstructionRevisions
            }
            Self::Export { .. } => ScheduleOperationKind::Export,
            Self::Import { .. } => ScheduleOperationKind::Import,
            Self::Create { .. } => ScheduleOperationKind::Create,
            Self::List { .. } => ScheduleOperationKind::List,
            Self::Show { .. } => ScheduleOperationKind::Show,
            Self::UpdateInstruction { .. } => ScheduleOperationKind::UpdateInstruction,
            Self::UpdateTiming { .. } => ScheduleOperationKind::UpdateTiming,
            Self::UpdateTimeout { .. } => ScheduleOperationKind::UpdateTimeout,
            Self::Disable { .. } => ScheduleOperationKind::Disable,
            Self::Enable { .. } => ScheduleOperationKind::Enable,
            Self::RunsList { .. } => ScheduleOperationKind::RunsList,
            Self::RunShow { .. } => ScheduleOperationKind::RunShow,
        }
    }

    /// The caller's operation identity, on every write.
    #[must_use]
    pub fn operation_id(&self) -> Option<&OperationId> {
        match self {
            Self::ShowInstruction { .. }
            | Self::ListInstructions { .. }
            | Self::ListInstructionRevisions { .. }
            | Self::Export { .. } => None,
            Self::CreateInstruction { operation_id, .. }
            | Self::UpdateInstructionTemplate { operation_id, .. }
            | Self::Import { operation_id, .. }
            | Self::Create { operation_id, .. }
            | Self::UpdateInstruction { operation_id, .. }
            | Self::UpdateTiming { operation_id, .. }
            | Self::UpdateTimeout { operation_id, .. }
            | Self::Disable { operation_id, .. }
            | Self::Enable { operation_id, .. } => Some(operation_id),
            Self::List { .. }
            | Self::Show { .. }
            | Self::RunsList { .. }
            | Self::RunShow { .. } => None,
        }
    }

    /// The schedule the request names, when it names one (a run-log filter included).
    #[must_use]
    pub fn schedule_id(&self) -> Option<&AutomationId> {
        match self {
            Self::Export { schedule_id }
            | Self::Show { schedule_id }
            | Self::UpdateInstruction { schedule_id, .. }
            | Self::UpdateTiming { schedule_id, .. }
            | Self::UpdateTimeout { schedule_id, .. }
            | Self::Disable { schedule_id, .. }
            | Self::Enable { schedule_id, .. } => Some(schedule_id),
            Self::RunsList { schedule_id, .. } => schedule_id.as_ref(),
            Self::CreateInstruction { .. }
            | Self::UpdateInstructionTemplate { .. }
            | Self::ShowInstruction { .. }
            | Self::ListInstructions { .. }
            | Self::ListInstructionRevisions { .. }
            | Self::Import { .. }
            | Self::Create { .. }
            | Self::List { .. }
            | Self::RunShow { .. } => None,
        }
    }

    /// The run the request names, when it names one.
    #[must_use]
    pub fn run_id(&self) -> Option<&ScheduleRunId> {
        match self {
            Self::RunShow { run_id } => Some(run_id),
            Self::CreateInstruction { .. }
            | Self::UpdateInstructionTemplate { .. }
            | Self::ShowInstruction { .. }
            | Self::ListInstructions { .. }
            | Self::ListInstructionRevisions { .. }
            | Self::Export { .. }
            | Self::Import { .. } => None,
            Self::Create { .. }
            | Self::List { .. }
            | Self::Show { .. }
            | Self::UpdateInstruction { .. }
            | Self::UpdateTiming { .. }
            | Self::UpdateTimeout { .. }
            | Self::Disable { .. }
            | Self::Enable { .. }
            | Self::RunsList { .. } => None,
        }
    }

    /// Whether the operation changes Central's state (and so is recorded by `operationId`).
    #[must_use]
    pub fn is_write(&self) -> bool {
        self.operation_id().is_some()
    }

    #[must_use]
    pub fn subject(&self) -> ScheduleRequestSubject {
        let (list_filter, run_filter, page) = match self {
            Self::CreateInstruction { .. }
            | Self::UpdateInstructionTemplate { .. }
            | Self::ShowInstruction { .. }
            | Self::ListInstructions { .. }
            | Self::ListInstructionRevisions { .. }
            | Self::Export { .. }
            | Self::Import { .. } => (None, None, None),
            Self::List {
                state,
                target,
                creator,
                limit,
                after_schedule_id,
            } => (
                Some(ScheduleListFilter {
                    state: *state,
                    target: target.clone(),
                    creator: creator.clone(),
                }),
                None,
                Some(ScheduleListPage::Schedules {
                    limit: *limit,
                    after_schedule_id: after_schedule_id.clone(),
                }),
            ),
            Self::RunsList {
                state,
                limit,
                after_run_id,
                ..
            } => (
                None,
                Some(RunListFilter { state: *state }),
                Some(ScheduleListPage::Runs {
                    limit: *limit,
                    after_run_id: after_run_id.clone(),
                }),
            ),
            Self::Create { .. }
            | Self::Show { .. }
            | Self::UpdateInstruction { .. }
            | Self::UpdateTiming { .. }
            | Self::UpdateTimeout { .. }
            | Self::Disable { .. }
            | Self::Enable { .. }
            | Self::RunShow { .. } => (None, None, None),
        };
        ScheduleRequestSubject {
            kind: self.kind(),
            operation_id: self.operation_id().cloned(),
            schedule_id: self.schedule_id().cloned(),
            run_id: self.run_id().cloned(),
            list_filter,
            run_filter,
            page,
        }
    }
}

#[cfg(test)]
#[path = "s4b_schedule_wire_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4b_schedule_wire_list_test.rs"]
mod list_tests;

#[cfg(test)]
#[path = "s4b_schedule_wire_view_test.rs"]
mod view_tests;
