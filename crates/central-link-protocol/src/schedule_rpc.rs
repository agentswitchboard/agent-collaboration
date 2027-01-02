#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b schedule RPCs on the machine link: one schedule command answered by Central, the
//! start Central sends a run's Mac, and the report the Mac sends back (schedules page, "One run,
//! start to finish"). Each reply is accepted only when it answers the request it correlates
//! with; anything else is a lost answer at the link boundary.
pub use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::{CorrelatedDispatchError, CorrelatedRpc, Envelope, Rpc, dispatch_correlated};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::{self, Debug};
use std::future::Future;
pub use workspace_ids::CentralSessionId;
use workspace_ids::{AutomationId, MachineId, SessionId};
use workspace_model::PostText;
use workspace_model::s4b_schedule_wire::{
    MAX_RUN_LIST_PAGE_BYTES, MAX_SCHEDULE_LIST_PAGE_BYTES, RunTimeoutSeconds, ScheduleCommandReply,
    ScheduleOperation, ScheduleRequestSubject, ScheduleResult, ScheduleRunId, StartAttempt,
};

const _: () =
    assert!(MAX_SCHEDULE_LIST_PAGE_BYTES + 64 * 1024 <= crate::LINK_MAX_EGRESS_TEXT_BYTES);
const _: () = assert!(MAX_RUN_LIST_PAGE_BYTES + 64 * 1024 <= crate::LINK_MAX_EGRESS_TEXT_BYTES);

/// One schedule call from a session on the Mac: the session's central id, the secret it was
/// issued, and what it asks. The secret is a presented credential, never printed.
#[derive(Clone, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleSessionCall<Secret, Input> {
    pub session_id: CentralSessionId,
    pub secret: Secret,
    pub input: Input,
}

impl<Secret, Input: Debug> Debug for ScheduleSessionCall<Secret, Input> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScheduleSessionCall")
            .field("session_id", &self.session_id)
            .field("input", &self.input)
            .finish_non_exhaustive()
    }
}

impl<'de, Secret: Deserialize<'de>, Input: Deserialize<'de>> Deserialize<'de>
    for ScheduleSessionCall<Secret, Input>
{
    fn deserialize<Wire: Deserializer<'de>>(wire: Wire) -> Result<Self, Wire::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedFields<Secret, Input> {
            session_id: CentralSessionId,
            secret: Secret,
            input: Input,
        }
        let fields: NamedFields<Secret, Input> = crate::link_typed_calls::named_map(wire)?;
        Ok(Self {
            session_id: fields.session_id,
            secret: fields.secret,
            input: fields.input,
        })
    }
}

pub use workspace_model::s4b_schedule_wire::{
    RunSummaryText, ScheduleRunOutcome, ScheduleRunReportKind, StartFailureReason,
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
    #[error("the reply acknowledges a different report for the same run and attempt")]
    OtherReport,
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
    type Request = ScheduleSessionCall<SessionSecret, ScheduleOperation>;
    type Reply = ScheduleCommandReply;
}

impl CorrelatedRpc for ScheduleCommandRpc {
    type ReplyContext = ScheduleReplyExpectation;
    type CheckedReply = CheckedScheduleReply;
    type InvalidReply = ScheduleReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        ScheduleReplyExpectation::from_operation(&request.input)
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
    #[must_use]
    pub fn from_operation(operation: &ScheduleOperation) -> Self {
        Self {
            subject: operation.subject(),
        }
    }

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

/// A single delegate start bound to the current parent attachment and enrollment.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartFreshSessionRun {
    pub endpoint_id: String,
    pub working_directory: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub workspace_id: workspace_ids::WorkspaceId,
    pub parent_central_session_id: CentralSessionId,
    pub create_grant: fleet_identity_protocol::SessionCreateGrant,
    pub launch_operation_id: workspace_model::s4b_schedule_wire::OperationId,
    pub organization_id: OrganizationId,
    pub enrollment_id: fleet_identity_protocol::EnrollmentId,
}

/// Central asks the run's Mac to prompt the session with the frozen instruction for one try.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartScheduleRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_launch: Option<Box<StartFreshSessionRun>>,
    pub run_id: ScheduleRunId,
    pub schedule_id: AutomationId,
    pub attempt: StartAttempt,
    pub due_at: workspace_model::Timestamp,
    pub machine_id: MachineId,
    pub session_id: SessionId,
    pub frozen_instruction: PostText,
    pub run_timeout_seconds: RunTimeoutSeconds,
    pub open_if_unloaded: OpensUnloadedSession,
    /// Advisory remaining Central reply budget in milliseconds, stamped right before the first
    /// socket write poll so the Mac can pace local admission without cross-machine UTC clock sync.
    /// Socket backpressure and network flight delay can still consume time after encoding; Central
    /// treats any reply timeout as `AnswerLost` and preserves same-attempt recovery so late Mac
    /// admission settles safely without duplicate execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_budget_ms: Option<u32>,
}

impl StartScheduleRun {
    /// Whether this start is addressed to the Mac that holds its session.
    #[must_use]
    pub fn is_addressed_to(&self, target: &ScheduleRunTarget) -> bool {
        self.machine_id == target.machine_id
            && self
                .fresh_launch
                .as_ref()
                .is_none_or(|fresh| fresh.organization_id == target.organization_id)
    }
}

/// Why a Mac did not hand a start to its handler, or refused the receipt the handler made.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum StartDispatchRefusal {
    #[error("the start's envelope is addressed to another organization or Mac")]
    TargetMismatch,
    #[error("the start's session is on another Mac than the one its envelope addresses")]
    AddressedToAnotherMac,
    #[error("the handler's receipt names another run or try")]
    InvalidReceipt(ScheduleReplyMismatch),
}

/// Central's envelope for one start: addressed to the Mac that holds the start's session, so a
/// sender can never address it to another Mac.
#[must_use]
pub fn start_schedule_run_envelope(
    organization_id: OrganizationId,
    start: StartScheduleRun,
) -> Envelope<ScheduleRunTarget, StartScheduleRun> {
    Envelope {
        target: ScheduleRunTarget {
            organization_id,
            machine_id: start.machine_id.clone(),
        },
        body: start,
    }
}

/// What the Mac's answer to `start` must be, for the sender to check it: the reply envelope
/// from the Mac that holds the start's session in `organization_id`, carrying the receipt for
/// the start's own run and try. Its target is the one [`start_schedule_run_envelope`] gives the
/// start.
#[must_use]
pub fn expect_start_schedule_run_receipt(
    organization_id: OrganizationId,
    start: &StartScheduleRun,
) -> StartScheduleRunExpectation {
    StartScheduleRunExpectation {
        target: ScheduleRunTarget {
            organization_id,
            machine_id: start.machine_id.clone(),
        },
        attempt: StartScheduleRunRpc::reply_context(start),
    }
}

/// Why a sender refused the Mac's answer to a start.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum StartReceiptRefusal {
    #[error("the receipt's envelope comes from another organization or Mac")]
    TargetMismatch,
    #[error("the receipt names another run or try")]
    InvalidReceipt(ScheduleReplyMismatch),
}

/// The one answer a start may get: from the Mac that holds its session, for its own run and
/// try. Only a whole reply envelope is checked, so no sender can skip whose answer it is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartScheduleRunExpectation {
    target: ScheduleRunTarget,
    attempt: RunAttemptExpectation,
}

impl StartScheduleRunExpectation {
    /// The Mac's receipt, accepted only when its envelope comes from the start's Mac in the
    /// start's organization and it names the start's own run and try.
    pub fn check_reply(
        self,
        reply: Envelope<ScheduleRunTarget, StartScheduleRunReceipt>,
    ) -> Result<StartScheduleRunReceipt, StartReceiptRefusal> {
        if reply.target != self.target {
            return Err(StartReceiptRefusal::TargetMismatch);
        }
        StartScheduleRunRpc::check_reply(self.attempt, reply.body)
            .map_err(StartReceiptRefusal::InvalidReceipt)
    }
}

/// The Mac's one way to take a start: the envelope must address this Mac, and the start must
/// name a session on the Mac the envelope addresses, before the handler sees it; the handler's
/// receipt must then name the start's own run and try.
///
/// The start's RPC is private to this module, so nothing outside it can hand a start to the
/// generic dispatch and skip the address check:
///
/// ```compile_fail,E0603
/// use central_link_protocol::schedule_rpc::StartScheduleRunRpc;
/// ```
pub async fn dispatch_start_schedule_run<Route, Handled>(
    this_mac: &ScheduleRunTarget,
    request: Envelope<ScheduleRunTarget, StartScheduleRun>,
    route: Route,
) -> Result<Envelope<ScheduleRunTarget, StartScheduleRunReceipt>, StartDispatchRefusal>
where
    Route: FnOnce(StartScheduleRun) -> Handled,
    Handled: Future<Output = StartScheduleRunReceipt>,
{
    if &request.target != this_mac {
        return Err(StartDispatchRefusal::TargetMismatch);
    }
    if !request.body.is_addressed_to(&request.target) {
        return Err(StartDispatchRefusal::AddressedToAnotherMac);
    }
    dispatch_correlated::<StartScheduleRunRpc, _, _>(this_mac, request, route)
        .await
        .map_err(|refusal| match refusal {
            CorrelatedDispatchError::TargetMismatch => StartDispatchRefusal::TargetMismatch,
            CorrelatedDispatchError::InvalidReply(mismatch) => {
                StartDispatchRefusal::InvalidReceipt(mismatch)
            }
        })
}

/// The Mac received the start for this try; how it went comes in its report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartScheduleRunReceipt {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub admission: StartScheduleRunAdmission,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StartScheduleRunAdmission {
    Accepted,
    // Only Macs up to 0.1.256 answer this, at their ninth run at once. A Mac refuses no run for
    // the number of runs any more (owner, 24 December: "remove the limits").
    CapacityFull,
}

/// The one run and try a start, a report or its reply is about. Private: a start's receipt is
/// checked only inside its whole envelope, by [`StartScheduleRunExpectation::check_reply`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunAttemptExpectation {
    run_id: ScheduleRunId,
    attempt: StartAttempt,
}

impl RunAttemptExpectation {
    fn matches(&self, run_id: &ScheduleRunId, attempt: StartAttempt) -> bool {
        &self.run_id == run_id && self.attempt == attempt
    }
}

// Central's start for one try of one run, sent to the run's Mac. The marker stays in this crate: the
// only ways in are `start_schedule_run_envelope`, `dispatch_start_schedule_run` and
// `expect_start_schedule_run_receipt`, so the generic dispatch can never skip the check that
// the start's session is on the addressed Mac. It is correlated, never an independent reply.
pub(crate) struct StartScheduleRunRpc;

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

/// Central's acknowledgement of one report, echoing its run, try and which report it was.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunReportReply {
    pub run_id: ScheduleRunId,
    pub attempt: StartAttempt,
    pub report_kind: ScheduleRunReportKind,
    pub result: ScheduleRunReportResult,
}

/// The one report an acknowledgement must answer: its run, its try and which report it was.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunReportExpectation {
    attempt: RunAttemptExpectation,
    report_kind: ScheduleRunReportKind,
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
    type ReplyContext = RunReportExpectation;
    type CheckedReply = ScheduleRunReportReply;
    type InvalidReply = ScheduleReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        RunReportExpectation {
            attempt: RunAttemptExpectation {
                run_id: request.run_id.clone(),
                attempt: request.attempt,
            },
            report_kind: request.outcome.kind(),
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        if !context.attempt.matches(&reply.run_id, reply.attempt) {
            return Err(ScheduleReplyMismatch::OtherRun);
        }
        if reply.report_kind != context.report_kind {
            return Err(ScheduleReplyMismatch::OtherReport);
        }
        Ok(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

#[cfg(test)]
#[path = "schedule_rpc_test.rs"]
mod tests;

#[cfg(test)]
#[path = "schedule_rpc_run_test.rs"]
mod run_tests;
