//! The permission requests the Router answers itself, without sending them to
//! a person: a call to one of the Router's own MCP tools (D84), or an action
//! inside the folders a scoped grant covers (D1 R18). Both need the running
//! turn the request belongs to; anything else goes to the approval dispatch.

use super::ActiveApprovalContext;
use crate::acp_transport::TransportRun;
use crate::mcp_http_server::RouterMcpTool;
use crate::owner_callback_routing::OwnerCallbackRouting;
use agent_client_protocol::schema::v1::{
    PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome,
};
use agent_client_protocol::{Error, Responder};
use provider_session_machines::session_turn_machine::TurnId;
use session_event_model::PermissionDenialDetail;

/// The option the Router selects for `request` in the running turn `scope`
/// on its own, or why it did not, so the request goes to a person.
pub(super) fn option_without_a_person(
    request: &RequestPermissionRequest,
    scope: (TransportRun, TurnId),
    callbacks: &OwnerCallbackRouting,
    behavior: &dyn crate::ProviderBehavior,
    router_tools: &[RouterMcpTool],
) -> Result<PermissionOptionId, PermissionDenialDetail> {
    if let Some(option) = crate::router_mcp_tool_allowance::router_mcp_tool_allowance(
        &request.tool_call,
        &request.options,
        router_tools,
        behavior,
    ) {
        return Ok(option);
    }
    let permission = crate::in_folder_allowance::InFolderPermission::from_offer(
        &request.tool_call,
        &request.options,
        &|action, title| behavior.stated_permission_target(action, title),
    );
    callbacks.select_in_folder_permission(
        request.session_id.0.as_ref(),
        request.tool_call.tool_call_id.0.as_ref(),
        scope,
        permission,
    )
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
