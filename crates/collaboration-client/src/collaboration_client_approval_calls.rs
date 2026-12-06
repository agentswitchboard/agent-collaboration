#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed calls to coordination's parent-session approval tools (`approvals/DEL-15`). They run
//! as the client's caller session: the Router refuses them unless the client presents that
//! session's Hop 1 bearer token.
//!
//! A write leaves this client with its operation id already fixed: the caller's own, or a
//! UUIDv7 minted here from the client's clock. So however the exchange ends — the Router's own
//! lost answer, this client's deadline, or a connection dropped mid-call — the caller holds
//! the id that recovers the write from Central's log.

use std::time::Duration;

use collaboration_protocol::McpEndpoint;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use switchboard_coordination_ports::approval_tools::{
    ApprovalDecideArguments, ApprovalListArguments, ApprovalLostAnswer, ApprovalOperationId,
    ApprovalPassOnArguments, ApprovalReadArguments, ApprovalToolRefusal, ApprovalToolResult,
    DecideApprovalAsSessionReply, ListApprovalsForSessionReply, PassOnApprovalReply,
    ReadApprovalForSessionReply,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{ToolAnswer, rejection_from_tool_failure};

/// The bound on one approval exchange. Longer than the Router's own 30-second Central budget,
/// which starts later (after admission and the proof lookup), so the Router's typed lost
/// answer arrives before this client gives up.
pub(crate) const APPROVAL_CALL_TIMEOUT: Duration = Duration::from_secs(45);

impl CollaborationClient {
    pub async fn approval_list(
        &self,
        arguments: ApprovalListArguments,
    ) -> Result<ApprovalToolResult<ListApprovalsForSessionReply>, ClientError> {
        self.approval_call("approval_list", &arguments).await
    }

    pub async fn approval_read(
        &self,
        arguments: ApprovalReadArguments,
    ) -> Result<ApprovalToolResult<ReadApprovalForSessionReply>, ClientError> {
        self.approval_call("approval_read", &arguments).await
    }

    /// Decides with the caller's operation id, or one minted here when it sent none.
    pub async fn approval_decide(
        &self,
        mut arguments: ApprovalDecideArguments,
    ) -> Result<ApprovalToolResult<DecideApprovalAsSessionReply>, ClientError> {
        let operation_id = self.fixed_operation_id(&mut arguments.operation_id)?;
        let answer = self.approval_call("approval_decide", &arguments).await;
        lost_write_recovers(answer, operation_id)
    }

    /// Passes on with the caller's operation id, or one minted here when it sent none.
    pub async fn approval_pass_on(
        &self,
        mut arguments: ApprovalPassOnArguments,
    ) -> Result<ApprovalToolResult<PassOnApprovalReply>, ClientError> {
        let operation_id = self.fixed_operation_id(&mut arguments.operation_id)?;
        let answer = self.approval_call("approval_pass_on", &arguments).await;
        lost_write_recovers(answer, operation_id)
    }

    /// The write's id: the one supplied, or a fresh UUIDv7 stamped from this client's clock.
    fn fixed_operation_id(
        &self,
        supplied: &mut Option<ApprovalOperationId>,
    ) -> Result<ApprovalOperationId, ClientError> {
        if supplied.is_none() {
            *supplied = Some(mint_operation_id(self.connection.clock()).ok_or(
                ClientError::InvalidRequest("the clock cannot stamp a UUIDv7"),
            )?);
        }
        supplied
            .clone()
            .ok_or(ClientError::InvalidRequest("operation id is missing"))
    }

    /// One approval tool call: its typed result, its typed refusal, or the gate's own
    /// structured refusal as a rejection.
    async fn approval_call<Arguments: Serialize, Reply: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &Arguments,
    ) -> Result<ApprovalToolResult<Reply>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid approval tool arguments"))?;
        match self
            .connection
            .answer_with_timeout(
                McpEndpoint::Coordination,
                tool,
                arguments,
                APPROVAL_CALL_TIMEOUT,
            )
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid approval tool result")),
            ToolAnswer::Failure(value) => ApprovalToolResult::<Reply>::deserialize(&value)
                .map_err(|_| unrecognised_tool_failure(value)),
        }
    }
}

/// A tool error that is not one of the approval family's typed refusals. Only an error that
/// itself declares nothing took effect (the gate's refusals, admission overload, argument
/// validation) is a definite rejection. Any other — `effect: "unknown"` (the listener
/// abandoning a call at shutdown), no effect at all, or a shape this client cannot read —
/// may follow a write that committed, so it is the unreadable answer it is.
fn unrecognised_tool_failure(failure: serde_json::Value) -> ClientError {
    if declares_no_effect(&failure) {
        rejection_from_tool_failure(failure)
    } else {
        ClientError::Protocol(TOOL_FAILURE_UNCERTAIN)
    }
}

/// Whether a tool error declares, in either of the Router's effect fields, that nothing took
/// effect.
fn declares_no_effect(failure: &serde_json::Value) -> bool {
    let no_effect = |effect: Option<&serde_json::Value>| {
        effect.and_then(serde_json::Value::as_str) == Some("none")
    };
    no_effect(failure.get("effect")) || no_effect(failure.pointer("/effects/mutation"))
}

/// The Router answered a tool error that does not show nothing took effect.
pub(crate) const TOOL_FAILURE_UNCERTAIN: &str =
    "API tool error does not show whether the call took effect";

/// A write whose exchange ended without an answer may have committed: it is answered as the
/// lost write it is, naming its id. A failure that proves the request never reached the
/// Router (no socket, refused connection) stays the client error it is.
pub(crate) fn lost_write_recovers<Reply>(
    answer: Result<ApprovalToolResult<Reply>, ClientError>,
    operation_id: ApprovalOperationId,
) -> Result<ApprovalToolResult<Reply>, ClientError> {
    match answer {
        Err(error) if may_have_reached_the_router(&error) => Ok(ApprovalToolResult::Refused(
            ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Write { operation_id }),
        )),
        Err(error) => Err(error),
        Ok(result) => Ok(result),
    }
}

fn may_have_reached_the_router(error: &ClientError) -> bool {
    match error {
        ClientError::Timeout => true,
        ClientError::Transport(source) => !matches!(
            source.kind(),
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::AddrNotAvailable
        ),
        // A garbled or missing answer after the request was accepted, or a tool error that does
        // not declare no effect, is no proof of no effect; only the HTTP layer's own refusals
        // (the bearer gate, a refused request) are.
        ClientError::Protocol(message) => !matches!(
            *message,
            crate::api_connection::BEARER_REFUSED | crate::api_connection::REQUEST_REFUSED
        ),
        // Each of these is decided before the request is sent, or is the Router's own answer
        // declaring that nothing took effect.
        ClientError::InvalidRequest(_)
        | ClientError::UnsupportedCapability(_)
        | ClientError::Discovery { .. }
        | ClientError::Rejected { .. }
        | ClientError::Overloaded { .. } => false,
    }
}

/// `None` when the clock reads a time a UUIDv7 cannot hold (before 1970, or past its 48-bit
/// millisecond range).
pub(crate) fn mint_operation_id(
    clock: &dyn router_clock::RuntimeClock,
) -> Option<ApprovalOperationId> {
    let sampled = clock.utc_now();
    let millis = u64::try_from(sampled.timestamp_millis())
        .ok()
        .filter(|millis| *millis < 1_u64 << 48)?;
    let stamp = uuid::Timestamp::from_unix(
        uuid::ContextV7::new(),
        millis / 1_000,
        sampled.timestamp_subsec_nanos(),
    );
    uuid::Uuid::new_v7(stamp).to_string().parse().ok()
}

#[cfg(test)]
#[path = "collaboration_client_approval_calls_test.rs"]
mod tests;
