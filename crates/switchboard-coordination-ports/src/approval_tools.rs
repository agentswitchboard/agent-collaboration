#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public parent-session approval tool contracts (`approvals/DEL-15`, rules R48 to R50) shared
//! by `/mcp/coordination`, the unified CLI (`agent-collaboration approval ...`), the
//! application, and the approval unit that implements [`ApprovalCoordinationPort`]: their
//! arguments, results, refusals and wording.
//!
//! A parent session lists, reads, decides and passes on the approvals Central routed to it.
//! Central owns every decision; these tools carry the call there with the session's sealed
//! secret and return Central's typed outcome unchanged. Consumers reach the approval wire only
//! through this module.
use std::{future::Future, pin::Pin};

use central_tool_port::{MessageCallerRefusal, MessageFrontRefusal};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use approval_request_protocol::{
    Answer, ApprovalDecision, ApprovalDestination, ApprovalRequestId, ApprovalSessionCall,
    ApprovalSummaryEnding, ApprovalSummaryState, Attachment, AttachmentKind, CentralTime,
    DecideApprovalAsSessionReply, DecideApprovalAsSessionRequest, DecidedBy, InvalidAnswer,
    ListApprovalsForSessionReply, ListApprovalsForSessionRequest, Location, OfferedOptionId,
    PassOnApprovalReply, PassOnApprovalRequest, ProposedChange, ProviderAnswer, QuestionAnswer,
    QuestionAnswerValue, QuestionFieldAnswer, QuestionFieldAnswers, QuestionFieldId,
    ReadApprovalForSessionReply, ReadApprovalForSessionRequest, RequestKind, RequestSummary,
    RequestView, SessionDecider, ToolInput, ToolKind, ToolRequestOffer,
};
pub use workspace_ids::{AdmittedLocalSession, MachineId, SessionId, SessionRef};

/// The id a decide or pass-on write carries so a repeat is answered once from Central's
/// 24-hour request log. Always a UUIDv7, supplied by the caller or minted by the Router.
pub type ApprovalOperationId = workspace_ids::RequestId;

mod approval_tool_arguments;
mod approval_tool_text;
pub use approval_tool_arguments::{
    ApprovalDecideArguments, ApprovalDecideCall, ApprovalListArguments, ApprovalPassOnArguments,
    ApprovalPassOnCall, ApprovalReadArguments,
};
pub use approval_tool_text::{
    APPROVAL_CLI_HELP, APPROVAL_DECIDE_DESCRIPTION, APPROVAL_LIST_DESCRIPTION,
    APPROVAL_PASS_ON_DESCRIPTION, APPROVAL_READ_DESCRIPTION, APPROVAL_TOOLS, approval_decide_text,
    approval_list_text, approval_pass_on_text, approval_read_text,
};

/// The application returns one typed outcome or one typed refusal to either transport.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "ApprovalToolResult_for_{Outcome}")]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ApprovalToolResult<Outcome> {
    Returned(Outcome),
    Refused(ApprovalToolRefusal),
}

impl<Outcome> From<Result<Outcome, ApprovalToolRefusal>> for ApprovalToolResult<Outcome> {
    fn from(result: Result<Outcome, ApprovalToolRefusal>) -> Self {
        match result {
            Ok(outcome) => Self::Returned(outcome),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

/// A refusal produced before Central's domain answer, in the order a call meets them:
/// the Hop 1 caller gate, the local caller admission, the local session proof, then Central's
/// proof check and the link. None carries a bearer token, a session secret or offer text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "reason",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ApprovalToolRefusal {
    InvalidArguments,
    InvalidCaller,
    /// Stage 1: the call carried no verified Hop 1 bearer for a session.
    AuthenticationRequired,
    Caller(MessageCallerRefusal),
    Front(MessageFrontRefusal),
    NoCentralLink,
    /// Stage 2: the calling session holds no Central proof on this Mac, so nothing was sent.
    SessionNotAdmitted,
    /// Stage 3: Central did not accept the session's proof.
    SessionProofNotAccepted,
    OperationIdUnavailable,
    /// Central's reply did not answer the request that was sent.
    UnexpectedReply,
    /// The request left this Mac and its answer was lost.
    AnswerLost(ApprovalLostAnswer),
    /// The Central call lane is full. Nothing was sent.
    CentralBusy,
    WaitLineDeadline,
    LinkChanged,
    RunRetired,
    TransportUnavailable,
}

/// Which request's answer was lost, and so how the caller recovers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ApprovalLostAnswer {
    /// A decide or pass-on: the operation id it was sent with, the caller's own or the one
    /// the Router minted. Central answers a repeat of that id with the same intent once,
    /// from what it recorded, for 24 hours.
    Write { operation_id: ApprovalOperationId },
    /// A list or read: nothing was recorded; ask again.
    Read {},
}

/// The approval unit resolves one call through its link to Central.
pub type ApprovalOperationFuture<'call, Outcome> =
    Pin<Box<dyn Future<Output = Result<Outcome, ApprovalToolRefusal>> + Send + 'call>>;

/// The approval unit supplies these four calls without exposing its link types. The caller is
/// the session the local admission owner attributed the call to after the Hop 1 gate; the unit
/// presents that session's Central proof and returns only a reply that answers this call.
pub trait ApprovalCoordinationPort: Send + Sync {
    fn check_available(&self) -> Result<(), ApprovalToolRefusal> {
        Ok(())
    }

    /// One page of the requests Central routed to the caller.
    fn list<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        cursor: Option<ApprovalRequestId>,
    ) -> ApprovalOperationFuture<'call, ListApprovalsForSessionReply>;

    /// One request the caller may see, or `NotVisible`.
    fn read<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: ApprovalRequestId,
    ) -> ApprovalOperationFuture<'call, ReadApprovalForSessionReply>;

    /// The caller's answer to one request.
    fn decide<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        call: ApprovalDecideCall,
    ) -> ApprovalOperationFuture<'call, DecideApprovalAsSessionReply>;

    /// Passes one request up to the caller's own parent, or to Central's people.
    fn pass_on<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        call: ApprovalPassOnCall,
    ) -> ApprovalOperationFuture<'call, PassOnApprovalReply>;
}

#[cfg(test)]
#[path = "approval_tools_test.rs"]
mod tests;
