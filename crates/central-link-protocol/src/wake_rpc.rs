#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a wake RPCs on the machine link (P6, P7): one wake command, and the first-fire wait,
//! each addressed to the caller's organization. A reply is accepted only when it echoes the
//! request it answers and its answer or error fits that request; anything else is a lost
//! answer at the link boundary, never a result handed to the caller.
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedRpc, Rpc};
use workspace_ids::WakeId;
use workspace_model::s4a_wake_wire::{
    FirstFireCursor, FirstFireReply, FirstFireResult, OperationId, WaitFirstFireRequest,
    WakeCommand, WakeCommandReply, WakeRequestSubject, WakeResult,
};

/// One S4a wake operation, answered by Central's wake service for the organization.
///
/// ```compile_fail,E0277
/// use central_link_protocol::wake_rpc::WakeCommandRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<WakeCommandRpc>();
/// ```
/// A write repeated with the same operation id is answered once; the repeat returns the
/// recorded answer.
pub struct WakeCommandRpc;

impl Rpc for WakeCommandRpc {
    type Target = OrganizationId;
    type Request = WakeCommand;
    type Reply = WakeCommandReply;
}

impl CorrelatedRpc for WakeCommandRpc {
    type ReplyContext = WakeReplyExpectation;
    type CheckedReply = CheckedWakeReply;
    type InvalidReply = WakeReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        WakeReplyExpectation::from_command(request)
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        context.check(reply)
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

/// Wait until one wake first fires, up to the request's timeout (P7).
///
/// ```compile_fail,E0277
/// use central_link_protocol::wake_rpc::WaitWakeFirstFireRpc;
/// use fleet_rpc::IndependentReplyRpc;
/// fn accepts_independent_reply<Call: IndependentReplyRpc>() {}
/// accepts_independent_reply::<WaitWakeFirstFireRpc>();
/// ```
pub struct WaitWakeFirstFireRpc;

impl Rpc for WaitWakeFirstFireRpc {
    type Target = OrganizationId;
    type Request = WaitFirstFireRequest;
    type Reply = FirstFireReply;
}

impl CorrelatedRpc for WaitWakeFirstFireRpc {
    type ReplyContext = FirstFireExpectation;
    type CheckedReply = CheckedFirstFireReply;
    type InvalidReply = WakeReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        FirstFireExpectation::from_request(request)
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

/// Why a reply was refused at the link boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WakeReplyMismatch {
    #[error("the reply echoes a different wake request")]
    OtherRequest,
    #[error("the reply's answer does not answer the request's operation")]
    AnswerDoesNotFit,
    #[error("the reply's error names a different operation, wake or delivery")]
    ErrorConcernsOtherRequest,
}

/// The request a wake command reply must answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeReplyExpectation {
    subject: WakeRequestSubject,
}

impl WakeReplyExpectation {
    #[must_use]
    pub fn from_command(command: &WakeCommand) -> Self {
        Self {
            subject: command.operation.subject(),
        }
    }

    pub fn check(self, reply: WakeCommandReply) -> Result<CheckedWakeReply, WakeReplyMismatch> {
        if reply.subject != self.subject {
            return Err(WakeReplyMismatch::OtherRequest);
        }
        match &reply.result {
            WakeResult::Answered(answer) => {
                if !answer.answers(&self.subject) {
                    return Err(WakeReplyMismatch::AnswerDoesNotFit);
                }
            }
            WakeResult::Failed(error) => {
                if !error.concerns(&self.subject) {
                    return Err(WakeReplyMismatch::ErrorConcernsOtherRequest);
                }
            }
        }
        Ok(CheckedWakeReply(reply))
    }
}

/// A wake command reply proven to answer the request that was sent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedWakeReply(WakeCommandReply);

impl CheckedWakeReply {
    #[must_use]
    pub fn result(&self) -> &WakeResult {
        &self.0.result
    }

    #[must_use]
    pub fn into_result(self) -> WakeResult {
        self.0.result
    }

    #[must_use]
    pub fn into_wire(self) -> WakeCommandReply {
        self.0
    }
}

/// The wait a first-fire reply must answer: the caller's wait id, the wake waited on and the
/// cursor the wait continued from. A reply for another wait on the same wake, whose cursor
/// belongs to that wait, is refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FirstFireExpectation {
    wait_id: OperationId,
    wake_id: WakeId,
    after_cursor: Option<FirstFireCursor>,
}

impl FirstFireExpectation {
    #[must_use]
    pub fn from_request(request: &WaitFirstFireRequest) -> Self {
        Self {
            wait_id: request.wait_id.clone(),
            wake_id: request.wake_id.clone(),
            after_cursor: request.after_cursor.clone(),
        }
    }

    pub fn check(self, reply: FirstFireReply) -> Result<CheckedFirstFireReply, WakeReplyMismatch> {
        if reply.wait_id != self.wait_id
            || reply.wake_id != self.wake_id
            || reply.after_cursor != self.after_cursor
        {
            return Err(WakeReplyMismatch::OtherRequest);
        }
        match &reply.result {
            FirstFireResult::Answered(_) => {}
            FirstFireResult::Failed(error) => {
                // `WakeOperationError::about_wait` always names the wake waited on.
                let about_this_wake = error.wake_id.as_ref() == Some(&self.wake_id);
                if !about_this_wake || error.operation_id.is_some() || error.delivery_id.is_some() {
                    return Err(WakeReplyMismatch::ErrorConcernsOtherRequest);
                }
            }
        }
        Ok(CheckedFirstFireReply(reply))
    }
}

/// A first-fire reply proven to answer the wait that was sent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedFirstFireReply(FirstFireReply);

impl CheckedFirstFireReply {
    #[must_use]
    pub fn result(&self) -> &FirstFireResult {
        &self.0.result
    }

    #[must_use]
    pub fn into_result(self) -> FirstFireResult {
        self.0.result
    }
}

#[cfg(test)]
#[path = "wake_rpc_test.rs"]
mod tests;
