#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b schedule RPCs on the machine link: one schedule command answered by Central, the
//! start Central sends a run's Mac, and the report the Mac sends back (schedules page, "One run,
//! start to finish"). Each reply is accepted only when it answers the request it correlates
//! with; anything else is a lost answer at the link boundary.
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{AutomationId, MachineId, SessionId};
use workspace_model::PostText;
use workspace_model::s4b_schedule_wire::{
    RunFailureSummary, ScheduleCommand, ScheduleCommandReply, ScheduleRequestSubject,
    ScheduleResult, ScheduleRunId, StartAttempt, StartFailureReason,
};

/// Why a reply was refused at the link boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ScheduleReplyMismatch {
    #[error("the reply echoes a different schedule request")]
    OtherRequest,
    #[error("the reply's answer does not answer the request's operation")]
    AnswerDoesNotFit,
    #[error("the reply's error names a different operation, schedule or run")]
    ErrorConcernsOtherRequest,
    #[error("the reply names a different run or attempt")]
    OtherRun,
}

/// One schedule or run-log operation, answered by Central's schedule service.
///
/// ```compile_fail,E0277
/// use central_link_protocol::schedule_rpc::ScheduleCommandRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<ScheduleCommandRpc>();
/// ```
pub struct ScheduleCommandRpc;

impl Rpc for ScheduleCommandRpc {
    type Target = OrganizationId;
    type Request = ScheduleCommand;
    type Reply = ScheduleCommandReply;
}

impl CorrelatedRpc for ScheduleCommandRpc {
    type ReplyContext = ScheduleReplyExpectation;
    type CheckedReply = CheckedScheduleReply;
    type InvalidReply = ScheduleReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        ScheduleReplyExpectation {
            subject: request.operation.subject(),
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.0
    }
}

/// The request a schedule command reply must answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScheduleReplyExpectation {
    subject: ScheduleRequestSubject,
}

impl ScheduleReplyExpectation {
    pub fn check(
        self,
        reply: ScheduleCommandReply,
    ) -> Result<CheckedScheduleReply, ScheduleReplyMismatch> {
        if reply.subject != self.subject {
            return Err(ScheduleReplyMismatch::OtherRequest);
        }
        match &reply.result {
            ScheduleResult::Answered(answer) => {
                if !answer.answers(&self.subject) {
                    return Err(ScheduleReplyMismatch::AnswerDoesNotFit);
                }
            }
            ScheduleResult::Failed(error) => {
                if !error.concerns(&self.subject) {
                    return Err(ScheduleReplyMismatch::ErrorConcernsOtherRequest);
                }
            }
        }
        Ok(CheckedScheduleReply(reply))
    }
}

/// A schedule command reply proven to answer the request that was sent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedScheduleReply(ScheduleCommandReply);

impl CheckedScheduleReply {
    #[must_use]
    pub fn result(&self) -> &ScheduleResult {
        &self.0.result
    }

    #[must_use]
    pub fn into_result(self) -> ScheduleResult {
        self.0.result
    }
}

/// The run's Mac, as Central addresses it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunTarget {
    pub organization_id: OrganizationId,
    pub machine_id: MachineId,
}

/// The Router opens a session that is not open before prompting it (owner, 19 November,
/// decision 2). Only `true` is accepted on the wire, so a start can never ask otherwise.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "bool", into = "bool")]
pub struct OpensUnloadedSession;

impl TryFrom<bool> for OpensUnloadedSession {
    type Error = &'static str;
    fn try_from(value: bool) -> Result<Self, Self::Error> {
        if value {
            Ok(Self)
        } else {
            Err("a schedule run always opens its session when it is not open")
        }
    }
}

impl From<OpensUnloadedSession> for bool {
    fn from(_: OpensUnloadedSession) -> Self {
        true
    }
}

impl JsonSchema for OpensUnloadedSession {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OpensUnloadedSession".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "boolean", "const": true})
    }
}

/// Central asks the run's Mac to prompt the session with the frozen instruction for one try.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartScheduleRun {
    pub run_id: ScheduleRunId,
    pub schedule_id: AutomationId,
    pub attempt: StartAttempt,
    pub due_at: workspace_model::Timestamp,
    pub machine_id: MachineId,
    pub session_id: SessionId,
    pub frozen_instruction: PostText,
    pub open_if_unloaded: OpensUnloadedSession,
}

impl StartScheduleRun {
    /// Whether this start is addressed to the Mac that holds its session.
    #[must_use]
    pub fn is_addressed_to(&self, target: &ScheduleRunTarget) -> bool {
        self.machine_id == target.machine_id
    }
}

/// The Mac received the start for this try; how it went comes in its report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartScheduleRunReceipt {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
}

/// The one run and try a start, a report or its reply is about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunAttemptExpectation {
    run_id: ScheduleRunId,
    attempt: StartAttempt,
}

impl RunAttemptExpectation {
    fn matches(&self, run_id: &ScheduleRunId, attempt: StartAttempt) -> bool {
        &self.run_id == run_id && self.attempt == attempt
    }
}

/// Central's start for one try of one run, sent to the run's Mac.
///
/// ```compile_fail,E0277
/// use central_link_protocol::schedule_rpc::StartScheduleRunRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<StartScheduleRunRpc>();
/// ```
pub struct StartScheduleRunRpc;

impl Rpc for StartScheduleRunRpc {
    type Target = ScheduleRunTarget;
    type Request = StartScheduleRun;
    type Reply = StartScheduleRunReceipt;
}

impl CorrelatedRpc for StartScheduleRunRpc {
    type ReplyContext = RunAttemptExpectation;
    type CheckedReply = StartScheduleRunReceipt;
    type InvalidReply = ScheduleReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        RunAttemptExpectation {
            run_id: request.run_id.clone(),
            attempt: request.attempt,
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        if context.matches(&reply.run_id, reply.attempt) {
            Ok(reply)
        } else {
            Err(ScheduleReplyMismatch::OtherRun)
        }
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

/// How one try went on the Mac.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleRunOutcome {
    /// The session accepted the turn, at this time on the Mac's clock.
    TurnAccepted {
        accepted_at: workspace_model::Timestamp,
    },
    /// The turn could not start; Central retries at the next five-minute mark or records a miss.
    StartFailed { reason: StartFailureReason },
    /// The turn ended.
    TurnFinished {},
    /// The turn failed, with what the Router reported.
    TurnFailed { summary: RunFailureSummary },
}

/// The Mac's report on one try of one run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportScheduleRunOutcome {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub outcome: ScheduleRunOutcome,
}

/// What Central did with a report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleRunReportResult {
    Recorded {},
    /// The same report was already recorded; nothing changed.
    AlreadyRecorded {},
    /// The report is for a try the run has moved past; nothing changed.
    StaleAttempt {},
    UnknownRun {},
}

/// Central's acknowledgement of one report, echoing its run and try.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunReportReply {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub result: ScheduleRunReportResult,
}

/// The Mac's report on one try, answered by Central.
///
/// ```compile_fail,E0277
/// use central_link_protocol::schedule_rpc::ReportScheduleRunOutcomeRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<ReportScheduleRunOutcomeRpc>();
/// ```
pub struct ReportScheduleRunOutcomeRpc;

impl Rpc for ReportScheduleRunOutcomeRpc {
    type Target = OrganizationId;
    type Request = ReportScheduleRunOutcome;
    type Reply = ScheduleRunReportReply;
}

impl CorrelatedRpc for ReportScheduleRunOutcomeRpc {
    type ReplyContext = RunAttemptExpectation;
    type CheckedReply = ScheduleRunReportReply;
    type InvalidReply = ScheduleReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        RunAttemptExpectation {
            run_id: request.run_id.clone(),
            attempt: request.attempt,
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        if context.matches(&reply.run_id, reply.attempt) {
            Ok(reply)
        } else {
            Err(ScheduleReplyMismatch::OtherRun)
        }
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

#[cfg(test)]
#[path = "schedule_rpc_test.rs"]
mod tests;
