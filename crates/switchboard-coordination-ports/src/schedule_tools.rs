#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public schedule and run-log tool contracts (schedules page, 19 and 23 November; the run log
//! is U16) shared by `/mcp/coordination`, the unified CLI (`agent-collaboration schedule ...`),
//! the application, and the schedule unit that implements [`ScheduleCoordinationPort`]: their
//! arguments, results, refusals and wording. Consumers reach the schedule wire only through
//! this module, so `agent-automation` stays behind it.
use std::{future::Future, pin::Pin};

use central_tool_port::{MessageCallerRefusal, MessageFrontRefusal};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use central_link_protocol::schedule_rpc::{ScheduleRunOutcome, StartScheduleRun};
pub use workspace_ids::{AdmittedLocalSession, AutomationId, MachineId, SessionId, SessionRef};
pub use workspace_model::automation_timing::TimingRule;
pub use workspace_model::s4b_schedule_wire::{
    MissedReason, OperationId, RunFailureSummary, RunTimeoutSeconds, SCHEDULE_GRID_SECONDS,
    SCHEDULE_RUN_RETRIES, ScheduleAnswer, ScheduleCaller, ScheduleChangeExtent,
    ScheduleCreatorView, ScheduleEnd, ScheduleErrorClass, ScheduleErrorCode, ScheduleErrorStage,
    ScheduleFieldName, ScheduleLifecycleState, ScheduleNextAction, ScheduleOperation,
    ScheduleOperationError, ScheduleOperationKind, SchedulePageLimit, ScheduleRequestSubject,
    ScheduleResult, ScheduleRunId, ScheduleRunStateKind, ScheduleRunSummaryParts,
    ScheduleRunSummaryView, ScheduleSummaryView, StartAttempt, StartFailureReason, ThreadOwnership,
};
pub use workspace_model::{PostText, Timestamp};

mod schedule_tool_arguments;
mod schedule_tool_text;
pub use schedule_tool_arguments::{
    ScheduleChange, ScheduleChangeArguments, ScheduleCreateArguments,
    ScheduleCreateInstructionArguments, ScheduleExportArguments, ScheduleImportArguments,
    ScheduleListArguments, ScheduleListInstructionRevisionsArguments,
    ScheduleListInstructionsArguments, ScheduleRunShowArguments, ScheduleRunsListArguments,
    ScheduleShowArguments, ScheduleShowInstructionArguments, ScheduleUpdateInstructionArguments,
    ScheduleUpdateInstructionTemplateArguments, ScheduleUpdateTimeoutArguments,
    ScheduleUpdateTimingArguments,
};
pub use schedule_tool_text::{
    SCHEDULE_CLI_HELP, SCHEDULE_CREATE_DESCRIPTION, SCHEDULE_CREATE_INSTRUCTION_DESCRIPTION,
    SCHEDULE_DISABLE_DESCRIPTION, SCHEDULE_ENABLE_DESCRIPTION, SCHEDULE_EXPORT_DESCRIPTION,
    SCHEDULE_IMPORT_DESCRIPTION, SCHEDULE_LIST_DESCRIPTION,
    SCHEDULE_LIST_INSTRUCTION_REVISIONS_DESCRIPTION, SCHEDULE_LIST_INSTRUCTIONS_DESCRIPTION,
    SCHEDULE_RUN_SHOW_DESCRIPTION, SCHEDULE_RUNS_LIST_DESCRIPTION, SCHEDULE_SHOW_DESCRIPTION,
    SCHEDULE_SHOW_INSTRUCTION_DESCRIPTION, SCHEDULE_TOOLS, SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION,
    SCHEDULE_UPDATE_INSTRUCTION_TEMPLATE_DESCRIPTION, SCHEDULE_UPDATE_TIMEOUT_DESCRIPTION,
    SCHEDULE_UPDATE_TIMING_DESCRIPTION, schedule_answer_text,
};

/// The application returns one typed outcome or one typed refusal to either transport.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "ScheduleToolResult_for_{Outcome}")]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleToolResult<Outcome> {
    Returned(Outcome),
    Refused(ScheduleToolRefusal),
}

impl<Outcome> From<Result<Outcome, ScheduleToolRefusal>> for ScheduleToolResult<Outcome> {
    fn from(result: Result<Outcome, ScheduleToolRefusal>) -> Self {
        match result {
            Ok(outcome) => Self::Returned(outcome),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

/// A refusal produced at the Router's coordination server, the application, the schedule
/// unit, or by Central (`operation`). None carries instruction text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "reason",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleToolRefusal {
    InvalidArguments,
    InvalidCaller,
    Caller(MessageCallerRefusal),
    Front(MessageFrontRefusal),
    NoCentralLink,
    /// The calling session is not registered with Central on this Mac, so it has no proof.
    SessionNotAdmitted,
    OperationIdUnavailable,
    /// Central's reply did not answer the request that was sent.
    UnexpectedReply,
    /// The request left this Mac and its answer was lost.
    AnswerLost(LostAnswer),
    /// The Central call lane is full. Nothing was sent.
    CentralBusy,
    WaitLineDeadline,
    LinkChanged,
    RunRetired,
    TransportUnavailable,
    /// Central refused or could not finish the operation.
    Operation(Box<ScheduleOperationError>),
}

/// Which request's answer was lost, and so how the caller recovers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LostAnswer {
    /// A write: the operation id it was sent with, the caller's own or the one the Router
    /// minted. Central's request log answers a repeat of that id once, with what it recorded,
    /// so sending the same request again with it never makes a second schedule.
    Write { operation_id: OperationId },
    /// A read: nothing was recorded; ask again.
    Read {},
}

impl LostAnswer {
    /// How to recover the lost answer to `operation`.
    #[must_use]
    pub fn of(operation: &ScheduleOperation) -> Self {
        match operation.operation_id() {
            Some(operation_id) => Self::Write {
                operation_id: operation_id.clone(),
            },
            None => Self::Read {},
        }
    }
}

/// Central's checked outcome as the tool returns it: its answer, or its error as a refusal.
impl From<ScheduleResult> for ScheduleToolResult<ScheduleAnswer> {
    fn from(result: ScheduleResult) -> Self {
        match result {
            ScheduleResult::Answered(answer) => Self::Returned(answer),
            ScheduleResult::Failed(error) => {
                Self::Refused(ScheduleToolRefusal::Operation(Box::new(error)))
            }
        }
    }
}

/// The schedule unit resolves one operation through its link to Central.
pub type ScheduleOperationFuture<'call, Outcome> =
    Pin<Box<dyn Future<Output = Result<Outcome, ScheduleToolRefusal>> + Send + 'call>>;

/// The schedule unit supplies these operations without exposing its link types. The caller is
/// the session the local admission owner attributed the call to; the unit sends it to Central
/// as the operation's caller and returns only a reply that answers this operation.
pub trait ScheduleCoordinationPort: Send + Sync {
    fn check_available(&self) -> Result<(), ScheduleToolRefusal> {
        Ok(())
    }

    /// Runs one of the schedule and run-log operations and returns Central's answer.
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> ScheduleOperationFuture<'call, ScheduleAnswer>;
}

#[cfg(test)]
#[path = "schedule_tools_test.rs"]
mod tests;

#[cfg(test)]
#[path = "schedule_tools_properties_test.rs"]
mod properties;
