//! Park pending agent calls before listener admission. Discovery and intercepted
//! session calls never dispatch through the agent tool handler.
use crate::collaboration_api_router::{
    MAX_REQUEST_BODY_BYTES, json_message_response, overloaded_http_response, overloaded_tool_result,
};
use crate::mcp_server::{
    call_abandoned_at_shutdown, caller_auth::pending_token_rejected_result,
    is_intercepted_session_tool_call,
};
use crate::session_read_admission::VerifiedHttpCaller;
use crate::tool_call_registry::ToolCallRegistry;
use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use collaboration_contracts::{McpAuthenticatedCaller, McpTokenAuthOutcome};
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ServerJsonRpcMessage, ServerResult};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) struct PendingBearerSettlement {
    pub(crate) waiters: Arc<Semaphore>,
    pub(crate) tool_calls: ToolCallRegistry,
    pub(crate) serves_session_reads: bool,
    pub(crate) serves_session_commands: bool,
}

enum PendingWaitOutcome {
    Settled(McpTokenAuthOutcome),
    AbortedAtShutdown,
}

pub(crate) async fn settle_pending_agent_tool_call(
    State(state): State<PendingBearerSettlement>,
    request: Request,
    next: Next,
) -> Response {
    if !matches!(
        request.extensions().get::<VerifiedHttpCaller>(),
        Some(VerifiedHttpCaller::PendingAgent(_))
    ) {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_REQUEST_BODY_BYTES).await else {
        return overloaded_http_response();
    };
    if let Ok(ClientJsonRpcMessage::Request(rpc)) = serde_json::from_slice(&bytes)
        && let ClientRequest::CallToolRequest(call) = rpc.request
        && !is_intercepted_session_tool_call(
            parts.uri.path(),
            &call.params.name,
            state.serves_session_reads,
            state.serves_session_commands,
        )
    {
        let respond = |result| {
            json_message_response(&ServerJsonRpcMessage::response(
                ServerResult::CallToolResult(result),
                rpc.id,
            ))
        };
        let Ok(permit) = state.waiters.try_acquire_owned() else {
            return respond(overloaded_tool_result());
        };
        let Some(VerifiedHttpCaller::PendingAgent(pending)) =
            parts.extensions.remove::<VerifiedHttpCaller>()
        else {
            return respond(pending_token_rejected_result());
        };
        // The HTTP future owns the wait, so disconnect drops it directly.
        let outcome = state
            .tool_calls
            .run(
                async move { PendingWaitOutcome::Settled(pending.settle().await) },
                CancellationToken::new(),
                |_| PendingWaitOutcome::AbortedAtShutdown,
            )
            .await;
        drop(permit);
        match outcome {
            PendingWaitOutcome::AbortedAtShutdown => return respond(call_abandoned_at_shutdown()),
            PendingWaitOutcome::Settled(McpTokenAuthOutcome::Authenticated(session)) => {
                parts.extensions.insert(VerifiedHttpCaller::Agent(
                    McpAuthenticatedCaller::Session(session),
                ));
            }
            PendingWaitOutcome::Settled(
                McpTokenAuthOutcome::Rejected | McpTokenAuthOutcome::AwaitingBind(_),
            ) => return respond(pending_token_rejected_result()),
        }
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}
