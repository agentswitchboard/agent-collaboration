//! Only the Router's own MCP tools can bypass approval dispatch.

use super::ActiveApprovalContext;
use crate::approval_turn_cancellation::AcpResponseTracking;
use crate::mcp_http_server::RouterMcpTool;
use agent_client_protocol::schema::v1::{
    PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome,
};
use agent_client_protocol::{Error, Responder};

pub(super) fn option_without_a_person(
    request: &RequestPermissionRequest,
    behavior: &dyn crate::ProviderBehavior,
    router_tools: &[RouterMcpTool],
) -> Option<PermissionOptionId> {
    crate::router_mcp_tool_allowance::router_mcp_tool_allowance(
        &request.tool_call,
        &request.options,
        router_tools,
        behavior,
    )
}

/// Replay a permission offer through ACP decoding and the provider's actual
/// matcher without exposing SDK types to provider adapters.
#[cfg(feature = "test-support")]
pub fn router_mcp_tool_allowance_for_test(
    offer: serde_json::Value,
    catalog: &[(&str, &str)],
    behavior: &dyn crate::ProviderBehavior,
) -> serde_json::Result<Option<String>> {
    let request: agent_client_protocol::schema::v1::RequestPermissionRequest =
        serde_json::from_value(offer)?;
    let tools: Vec<_> = catalog
        .iter()
        .map(|&(server, tool)| RouterMcpTool {
            server: server.to_owned(),
            tool: tool.to_owned(),
        })
        .collect();
    Ok(option_without_a_person(&request, behavior, &tools).map(|id| id.0.to_string()))
}

/// Answers with `option` while the turn's response is still open; otherwise,
/// or once the turn has moved on, the request is answered cancelled unless the peer withdrew it.
pub(super) fn answer_without_a_person<P: crate::AcpRequestPayloads>(
    context: &ActiveApprovalContext<P>,
    responder: Responder<RequestPermissionResponse>,
    option: PermissionOptionId,
    callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
) -> Result<(), Error> {
    if responder.cancellation().is_cancelled() {
        callback_claims.retire_or_suppress_withdrawn(responder.id());
        drop(responder);
        return Ok(());
    }
    let declined = RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled);
    let Some(guard) = context.track_response(
        "session/request_permission",
        responder.id(),
        responder.cancellation(),
    ) else {
        if responder.cancellation().is_cancelled() {
            callback_claims.retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            return Ok(());
        }
        return responder.respond(declined);
    };
    let selected = RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
        SelectedPermissionOutcome::new(option),
    ));
    guard.commit(|disposition| match disposition {
        crate::approval_response_barrier::ResponseCommitDisposition::Open => {
            responder.respond(selected)
        }
        crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
            responder.respond(declined)
        }
        crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
            callback_claims.retire_or_suppress_withdrawn(responder.id());
            drop(responder);
            Ok(())
        }
    })
}
