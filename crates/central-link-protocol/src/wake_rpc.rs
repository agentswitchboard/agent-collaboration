#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4a wake RPCs on the machine link (P6, P7): one wake command, and the first-fire wait,
//! each addressed to the caller's organization and sent by one of the Mac's sessions with its
//! session secret. The wire names no caller: Central acts for the session whose secret it
//! admitted, so an owner never crosses the machine link. A reply is accepted only when it
//! echoes the request it answers and its answer or error fits that request; anything else is
//! a lost answer at the link boundary, never a result handed to the caller.
pub use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::{CorrelatedRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::{self, Debug};
pub use workspace_ids::CentralSessionId;
use workspace_ids::WakeId;
use workspace_model::s4a_wake_wire::{
    FirstFireCursor, FirstFireReply, FirstFireResult, FirstFireWaitSeconds, OperationId,
    WakeCommandReply, WakeOperation, WakeRequestSubject, WakeResult,
};

/// A listed page of wakes, with the reply frame around it (its correlation, the echoed request
/// subject with its one session filter, and the typed-call wrapper), always fits one outbound
/// frame, so a valid page is never swapped for a fault and never loses its continuation.
const _: () = assert!(
    workspace_model::s4a_wake_wire::MAX_WAKE_LIST_PAGE_BYTES + 64 * 1024
        <= crate::LINK_MAX_EGRESS_TEXT_BYTES
);

/// One wake call from a session on the Mac: the session's central id, the secret it was
/// issued, and what it asks. The secret is a presented credential, never printed.
#[derive(Clone, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeSessionCall<Secret, Input> {
    pub session_id: CentralSessionId,
    pub secret: Secret,
    pub input: Input,
}

impl<Secret, Input: Debug> Debug for WakeSessionCall<Secret, Input> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WakeSessionCall")
            .field("session_id", &self.session_id)
            .field("input", &self.input)
            .finish_non_exhaustive()
    }
}

impl<'de, Secret: Deserialize<'de>, Input: Deserialize<'de>> Deserialize<'de>
    for WakeSessionCall<Secret, Input>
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

/// One first-fire wait a session asks for: its own wait id, the wake it waits on, how long it
/// may hold (60 seconds when unstated) and the cursor a `timedOut` answer gave it to continue.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitFirstFireSessionInput {
    pub wait_id: OperationId,
    pub wake_id: WakeId,
    #[serde(default)]
    pub timeout_seconds: FirstFireWaitSeconds,
    #[serde(default)]
    pub after_cursor: Option<FirstFireCursor>,
}

impl<'de> Deserialize<'de> for WaitFirstFireSessionInput {
    fn deserialize<Wire: Deserializer<'de>>(wire: Wire) -> Result<Self, Wire::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedFields {
            wait_id: OperationId,
            wake_id: WakeId,
            #[serde(default)]
            timeout_seconds: FirstFireWaitSeconds,
            #[serde(default)]
            after_cursor: Option<FirstFireCursor>,
        }
        let fields: NamedFields = crate::link_typed_calls::named_map(wire)?;
        Ok(Self {
            wait_id: fields.wait_id,
            wake_id: fields.wake_id,
            timeout_seconds: fields.timeout_seconds,
            after_cursor: fields.after_cursor,
        })
    }
}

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
    type Request = WakeSessionCall<SessionSecret, WakeOperation>;
    type Reply = WakeCommandReply;
}

impl CorrelatedRpc for WakeCommandRpc {
    type ReplyContext = WakeReplyExpectation;
    type CheckedReply = CheckedWakeReply;
    type InvalidReply = WakeReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        WakeReplyExpectation::from_operation(&request.input)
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
    type Request = WakeSessionCall<SessionSecret, WaitFirstFireSessionInput>;
    type Reply = FirstFireReply;
}

impl CorrelatedRpc for WaitWakeFirstFireRpc {
    type ReplyContext = FirstFireExpectation;
    type CheckedReply = CheckedFirstFireReply;
    type InvalidReply = WakeReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        FirstFireExpectation::from_session_wait(&request.input)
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
    pub fn from_operation(operation: &WakeOperation) -> Self {
        Self {
            subject: operation.subject(),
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
    pub fn from_session_wait(wait: &WaitFirstFireSessionInput) -> Self {
        Self {
            wait_id: wait.wait_id.clone(),
            wake_id: wait.wake_id.clone(),
            after_cursor: wait.after_cursor.clone(),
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

#[cfg(test)]
#[path = "wake_rpc_first_fire_test.rs"]
mod first_fire_tests;

#[cfg(test)]
#[path = "wake_rpc_session_wire_test.rs"]
mod session_wire_tests;
