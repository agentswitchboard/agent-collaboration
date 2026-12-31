#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public wake tool contracts shared by `/mcp/coordination`, the unified CLI
//! (`agent-collaboration wake ...`), the application, and the wake unit that implements
//! [`WakeCoordinationPort`]: their arguments, results, refusals and wording.
use std::{future::Future, pin::Pin};

use central_tool_port::{MessageCallerRefusal, MessageFrontRefusal};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use workspace_ids::{AdmittedLocalSession, SessionId, SessionRef, WakeId};
pub use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, FirstFireCursor, FirstFireWaitSeconds, OperationId, WakeAnswer, WakeOperation,
    WakeOperationError,
};

mod wake_tool_arguments;
mod wake_tool_text;
pub use wake_tool_arguments::{
    WakeDeliveryChange, WakeDeliveryListArguments, WakeDeliveryShowArguments,
    WakeDeliveryWriteArguments, WakeLifecycleArguments, WakeLifecycleChange, WakeListArguments,
    WakeOperationShowArguments, WakeSendArguments, WakeShowArguments, WakeWaitFirstFireArguments,
};
pub use wake_tool_text::{
    WAKE_CANCEL_DESCRIPTION, WAKE_CLI_HELP, WAKE_DELIVERY_DISCARD_DESCRIPTION,
    WAKE_DELIVERY_LIST_DESCRIPTION, WAKE_DELIVERY_RECONCILE_DESCRIPTION,
    WAKE_DELIVERY_SHOW_DESCRIPTION, WAKE_DISCARD_DELIVERY_DESCRIPTION, WAKE_LIST_DESCRIPTION,
    WAKE_OPERATION_SHOW_DESCRIPTION, WAKE_PAUSE_DESCRIPTION, WAKE_RESUME_DESCRIPTION,
    WAKE_RETRY_DELIVERY_DESCRIPTION, WAKE_SEND_DESCRIPTION, WAKE_SHOW_DESCRIPTION, WAKE_TOOLS,
    WAKE_WAIT_FIRST_FIRE_DESCRIPTION, first_fire_text, wake_answer_text,
};

/// At most this many first-fire waits are held at once on one Router (P7).
pub const MAX_FIRST_FIRE_WAITS_PER_ROUTER: usize = 16;

/// The application returns one typed outcome or one typed refusal to either transport.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "WakeToolResult_for_{Outcome}")]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum WakeToolResult<Outcome> {
    Returned(Outcome),
    Refused(WakeToolRefusal),
}

impl<Outcome> From<Result<Outcome, WakeToolRefusal>> for WakeToolResult<Outcome> {
    fn from(result: Result<Outcome, WakeToolRefusal>) -> Self {
        match result {
            Ok(outcome) => Self::Returned(outcome),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

/// A refusal produced at the Router's coordination server, the application, the wake unit,
/// or by Central (`operation`). None carries request text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "reason",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum WakeToolRefusal {
    InvalidArguments,
    InvalidCaller,
    Caller(MessageCallerRefusal),
    Front(MessageFrontRefusal),
    NoCentralLink,
    /// The calling session is not registered with Central on this Mac, so it has no proof.
    SessionNotAdmitted,
    OperationIdUnavailable,
    /// Already [`MAX_FIRST_FIRE_WAITS_PER_ROUTER`] first-fire waits on this Router.
    WaitCapacityReached,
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
    Operation(Box<WakeOperationError>),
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
    /// A write: its operation id, the caller's own or the one the Router minted, so
    /// `wake_operation_show` recovers what Central did and a resend is answered once.
    Write { operation_id: OperationId },
    /// A read or a first-fire wait: nothing was recorded; ask again.
    Read {},
}

impl LostAnswer {
    /// How to recover the lost answer to `operation`.
    #[must_use]
    pub fn of(operation: &WakeOperation) -> Self {
        // Every write carries its operation id; the operation lookup carries one but records
        // nothing, so it is recovered by asking again.
        match operation.operation_id() {
            Some(operation_id) if operation.is_write() => Self::Write {
                operation_id: operation_id.clone(),
            },
            Some(_) | None => Self::Read {},
        }
    }
}

/// The application checks a first-fire wait's arguments before handing it to the port.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FirstFireWait {
    /// The Router's UUIDv7 for this wait, echoed by Central's reply.
    pub wait_id: OperationId,
    pub wake_id: WakeId,
    pub timeout: FirstFireWaitSeconds,
    pub after_cursor: Option<FirstFireCursor>,
}

/// The wake unit resolves one operation through its link to Central.
pub type WakeOperationFuture<'call, Outcome> =
    Pin<Box<dyn Future<Output = Result<Outcome, WakeToolRefusal>> + Send + 'call>>;

/// The wake unit supplies these operations without exposing its link types. The caller is
/// the session the local admission owner attributed the call to.
pub trait WakeCoordinationPort: Send + Sync {
    fn check_available(&self) -> Result<(), WakeToolRefusal> {
        Ok(())
    }

    /// Runs a wake operation and returns Central's answer for it.
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: WakeOperation,
    ) -> WakeOperationFuture<'call, WakeAnswer>;

    /// Holds until the wake first fires, pauses, ends or the wait times out.
    fn wait_first_fire<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        wait: FirstFireWait,
    ) -> WakeOperationFuture<'call, FirstFireAnswer>;
}

#[cfg(test)]
#[path = "wake_tools_test.rs"]
mod tests;
