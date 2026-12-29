//! Hop 1 MCP caller extraction and `callerSessionId` anti-spoof enforcement.
//!
//! These checks run on the caller [`super::named_caller`] decided: an admitted chat that names
//! itself on this Mac is already its session here, not `Unproven`.

use collaboration_client::ConversationActor;
use collaboration_contracts::{
    AuthenticatedSessionCreator, BearerlessSessionCall, McpAuthenticatedCaller,
    SessionMcpTokenAuthenticator,
};
use collaboration_protocol::{McpEndpoint, OperationId, ProviderIdentity, SessionId, SessionRef};
use rmcp::model::CallToolResult;
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value};
use switchboard_harness_baseline::RouterTools;

use super::structured_tool_error;
use crate::session_read_admission::VerifiedHttpCaller;

/// The caller the HTTP auth middleware verified. A request it never saw is unproven.
pub(super) fn verified_http_caller(context: &RequestContext<RoleServer>) -> VerifiedHttpCaller {
    context
        .extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<VerifiedHttpCaller>())
        .cloned()
        .unwrap_or(VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven))
}

/// The agent caller inside an agent tool's handler. `call_tool` already refused every read
/// credential through [`resolve_agent_caller`] before any handler runs, so a reader never gets here;
/// if one did, it would be no more than unproven.
pub(super) fn authenticated_caller(context: &RequestContext<RoleServer>) -> McpAuthenticatedCaller {
    match verified_http_caller(context) {
        VerifiedHttpCaller::Agent(caller) => caller,
        VerifiedHttpCaller::PendingAgent(pending) => pending
            .resolved_caller()
            .unwrap_or(McpAuthenticatedCaller::Unproven),
        VerifiedHttpCaller::Reader(_) => McpAuthenticatedCaller::Unproven,
    }
}

/// The agent caller of an agent tool. A read credential (a workspace ticket or a local owner
/// proof) reaches only the session read and command tools, so every other tool refuses it here,
/// before caller binding, admission or any effect.
pub(crate) fn resolve_agent_caller(
    caller: VerifiedHttpCaller,
) -> Result<McpAuthenticatedCaller, Box<CallToolResult>> {
    match caller {
        VerifiedHttpCaller::Agent(caller) => Ok(caller),
        VerifiedHttpCaller::PendingAgent(_) => Err(Box::new(pending_token_rejected_result())),
        VerifiedHttpCaller::Reader(_) => Err(Box::new(structured_tool_error(serde_json::json!({
            "kind": "readCredentialNotAccepted",
            "stage": "authentication",
            "effect": "none",
            "message": "a workspace ticket or local owner proof reaches only the session read and command tools",
        })))),
    }
}

pub(crate) fn pending_token_rejected_result() -> CallToolResult {
    structured_tool_error(serde_json::json!({
        "kind": "authenticationRequired",
        "stage": "authentication",
        "effect": "none",
        "message": "session Hop 1 bearer token was revoked before binding completed",
    }))
}

/// Owner-socket-only keep-warm management tools. On `LoopbackTcp`, these are
/// refused unconditionally with `ownerSocketRequired` before caller admission;
/// on the `0600` owner Unix socket, the local owner CLI invokes them without an
/// agent's Hop 1 bearer token. `keep_warm_toggle` is not one of them: a live
/// session turns its own keep-warm on or off under ordinary caller binding.
pub(super) fn is_owner_socket_keep_warm_tool(tool_name: &str) -> bool {
    switchboard_coordination_ports::keep_warm_tools::KEEP_WARM_OWNER_SOCKET_TOOLS
        .contains(&tool_name)
}

/// Enforces caller binding on coordination and workspace tools:
/// - When a verified Hop 1 bearer token is present:
///   - If `callerSessionId` is supplied and differs from the bound session -> hard refuse.
///   - If `callerSessionId` is omitted or null -> bind it directly to the authenticated session.
/// - When the caller is `Unproven` (bearerless) AND `callerSessionId` names a session with
///   an active bound Hop 1 token or is an admitted session -> hard refuse with
///   `authenticationRequired` so bearerless calls cannot downgrade/impersonate a
///   Hop-1-protected session (owner-socket-only `keep_warm_*` tools proceed to their
///   unconditional `ownerSocketRequired` gate).
/// - Otherwise a bearerless call naming a session answers a [`BearerlessSessionCall`]. The
///   caller holds it until the call ends, so admitting that session waits for the call
///   instead of letting it act on the credential admission commits.
pub(super) fn enforce_bound_caller_session_id(
    endpoint: McpEndpoint,
    owner_socket: bool,
    tool_name: &str,
    caller: &McpAuthenticatedCaller,
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    arguments: &mut Option<Map<String, Value>>,
) -> Result<Option<BearerlessSessionCall>, Box<CallToolResult>> {
    if !matches!(endpoint, McpEndpoint::Coordination | McpEndpoint::Workspace) {
        return Ok(None);
    }
    // Keep-warm tools are owner-socket-only: on Model TCP (`!owner_socket`), ALL callers
    // (authenticated or bearerless) must hit the unconditional `ownerSocketRequired` refusal
    // before any caller-ID validation.
    if !owner_socket && is_owner_socket_keep_warm_tool(tool_name) {
        return Ok(None);
    }
    let McpAuthenticatedCaller::Session(bound) = caller else {
        if !is_owner_socket_keep_warm_tool(tool_name)
            && let Some(authenticator) = authenticator
            && let Some(Value::String(supplied)) = arguments
                .as_ref()
                .and_then(|map| map.get("callerSessionId"))
            && let Ok(session_id) = SessionId::try_from(supplied.clone())
        {
            return authenticator
                .begin_bearerless_call(&session_id)
                .map(Some)
                .map_err(|_| Box::new(token_required_error(endpoint, authenticator, &session_id)));
        }
        return Ok(None);
    };
    let bound_session_id = String::from(bound.session_id.clone());
    let map = arguments.get_or_insert_with(Map::new);
    match map.get("callerSessionId") {
        Some(Value::String(supplied)) if supplied == &bound_session_id => Ok(None),
        Some(Value::Null) | None => {
            map.insert(
                "callerSessionId".to_owned(),
                Value::String(bound_session_id),
            );
            Ok(None)
        }
        Some(_) => Err(Box::new(caller_mismatch_error())),
    }
}

/// The parent-session approval tools act with the caller session's sealed Central secret, so
/// they fail closed on every listener (the owner socket included) unless the HTTP middleware
/// verified a Hop 1 bearer for a session. This runs before caller admission, before the local
/// proof lookup and before any Central call.
pub(super) fn require_verified_session_caller(
    caller: &McpAuthenticatedCaller,
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    arguments: Option<&Map<String, Value>>,
) -> Result<(), Box<CallToolResult>> {
    match caller {
        McpAuthenticatedCaller::Session(_) => Ok(()),
        McpAuthenticatedCaller::Unproven => {
            let named = arguments
                .and_then(|arguments| arguments.get("callerSessionId")?.as_str())
                .and_then(|named| SessionId::try_from(named.to_owned()).ok());
            if let Some(refused) = router_started_session_error(
                McpEndpoint::Coordination,
                authenticator,
                named.as_ref(),
                None,
            ) {
                return Err(Box::new(refused));
            }
            Err(Box::new(structured_tool_error(serde_json::json!({
                "kind": "authenticationRequired",
                "stage": "authentication",
                "effect": "none",
                "message": "approval tools require the calling session's own Hop 1 bearer token, or an admitted interactive chat that names itself in callerSessionId on its own Mac. To admit a chat its owner opened, run `codex-router session admit` in it.",
            }))))
        }
    }
}

pub(super) fn token_required_error(
    endpoint: McpEndpoint,
    authenticator: &dyn SessionMcpTokenAuthenticator,
    session_id: &SessionId,
) -> CallToolResult {
    router_started_session_error(endpoint, Some(authenticator), Some(session_id), None)
        .unwrap_or_else(bearer_required_for_bound_session_error)
}

/// A session that the Router started has our tools from a server that sends its token. Another
/// server of ours, from the person's own settings, sends none: the refusal then names the one
/// to use. `None` when the call names no session that the Router started; the tool then keeps
/// its own refusal.
fn router_started_session_error(
    endpoint: McpEndpoint,
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    named: Option<&SessionId>,
    operation_id: Option<&OperationId>,
) -> Option<CallToolResult> {
    if !authenticator?.is_router_launched(named?) {
        return None;
    }
    let tools = match endpoint {
        McpEndpoint::Session => RouterTools::Session,
        McpEndpoint::Coordination => RouterTools::Coordination,
        McpEndpoint::Workspace => RouterTools::Workspace,
        McpEndpoint::Connectors => return Some(bearer_required_for_bound_session_error()),
    };
    let mut refusal = serde_json::json!({
        "kind": "authenticationRequired",
        "stage": "authentication",
        "effect": "none",
        "message": format!(
            "The Router started this session, and this MCP server does not send the session's token. Use the same tool of `{}`.",
            tools.session_server()
        ),
    });
    if let (Some(operation_id), Some(fields)) = (operation_id, refusal.as_object_mut()) {
        fields.insert("operationId".to_owned(), serde_json::json!(operation_id));
    }
    Some(structured_tool_error(refusal))
}

fn bearer_required_for_bound_session_error() -> CallToolResult {
    structured_tool_error(serde_json::json!({
        "kind": "authenticationRequired",
        "stage": "authentication",
        "effect": "none",
        "message": "session requires a Hop 1 bearer token; bearerless calls cannot impersonate a token-bound session. A session the Router started sends the token its MCP configuration already holds. A chat its owner opened needs no token on its own Mac: run `codex-router session admit` in it, then name it by its exact session identity.",
    }))
}

fn caller_mismatch_error() -> CallToolResult {
    structured_tool_error(serde_json::json!({
        "kind": "callerMismatch",
        "stage": "authentication",
        "effect": "none",
        "message": "callerSessionId does not match the authenticated Hop 1 MCP session",
    }))
}

/// Enforces Hop 1 caller identity on `conversation_settings_set` and
/// `conversation_settings_accept`:
/// - When a verified Hop 1 bearer token is present (`Session(bound)`), `actor`
///   must name that exact bound `SessionRef` (spoofing another session or a human
///   Owner fails closed with `callerMismatch`).
/// - On the model-facing listener (`!owner_socket`) when Hop 1 authentication is
///   configured (`authenticator.is_some()`), ANY bearerless (`Unproven`) caller
///   claiming a `Session` actor fails closed with `authenticationRequired` (never
///   relying on whether the claimed session currently holds a local token, closing
///   impersonation of remote-created or synthetic actors). `Human` actors on Model
///   TCP proceed to D76's unconditional `ModelTcp` `WrongActor` refusal.
pub(super) fn enforce_settings_caller(
    owner_socket: bool,
    caller: &McpAuthenticatedCaller,
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    actor: &ProviderIdentity,
) -> Result<(), Box<CallToolResult>> {
    let claimed_session = actor.session();
    match caller {
        McpAuthenticatedCaller::Session(bound) => {
            if claimed_session == Some(bound) {
                Ok(())
            } else {
                Err(Box::new(caller_mismatch_error()))
            }
        }
        McpAuthenticatedCaller::Unproven => {
            if !owner_socket
                && let (Some(authenticator), Some(claimed)) = (authenticator, claimed_session)
            {
                return Err(Box::new(token_required_error(
                    McpEndpoint::Session,
                    authenticator,
                    &claimed.session_id,
                )));
            }
            Ok(())
        }
    }
}

/// Resolves whether a `conversation_create` / `conversation_create_and_prompt`
/// call carries a verified Hop 1 live session creator whose claimed `createdBy`
/// matches the authenticated session.
///
/// - Unproven callers return `Ok(None)` so they hit the unauthenticated create
///   path (which fails closed with `AuthenticationRequired` whenever Central
///   start admission is active, including on the owner local Unix socket).
/// - Authenticated sessions whose `createdBy` is not an exact match for the
///   bound `SessionRef` are hard-refused with `AuthenticationRequired`.
pub(super) fn resolve_authenticated_create_caller(
    caller: &McpAuthenticatedCaller,
    created_by: &ConversationActor,
    operation_id: OperationId,
) -> Result<Option<AuthenticatedSessionCreator>, Box<CallToolResult>> {
    let Some(creator) = AuthenticatedSessionCreator::from_authenticated_caller(caller) else {
        return Ok(None);
    };
    if conversation_actor_session(created_by).as_ref() == Some(creator.session()) {
        return Ok(Some(creator));
    }
    Err(Box::new(structured_tool_error(serde_json::json!({
        "kind": "authenticationRequired",
        "stage": "validation",
        "effect": "none",
        "message": "createdBy does not match the authenticated Hop 1 MCP session",
        "operationId": operation_id,
    }))))
}

/// The session `actor` names; `None` for a person and for an identity that names no session.
pub(super) fn conversation_actor_session(actor: &ConversationActor) -> Option<SessionRef> {
    match actor {
        ConversationActor::Session(session) => Some(session.clone()),
        ConversationActor::Typed(identity) => ProviderIdentity::from_board_identity(identity)
            .ok()
            .and_then(|provider| provider.session().cloned()),
    }
}

/// The refusal of a create that no proven session asked for.
pub(super) fn unproven_create_error(
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    created_by: &ConversationActor,
    operation_id: &OperationId,
    message: &'static str,
) -> CallToolResult {
    let named = conversation_actor_session(created_by).map(|session| session.session_id);
    router_started_session_error(
        McpEndpoint::Session,
        authenticator,
        named.as_ref(),
        Some(operation_id),
    )
    .unwrap_or_else(|| {
        structured_tool_error(serde_json::json!({
            "kind": "authenticationRequired",
            "stage": "validation",
            "effect": "none",
            "message": message,
            "operationId": operation_id,
        }))
    })
}

/// A bearer always acts as its bound session, including when sent over the owner socket.
pub(super) fn enforce_session_control_caller(
    owner_socket: bool,
    caller: &McpAuthenticatedCaller,
    authenticator: Option<&dyn SessionMcpTokenAuthenticator>,
    requested_by: &ProviderIdentity,
    operation_id: &OperationId,
) -> Result<(), Box<CallToolResult>> {
    let verified = match caller {
        McpAuthenticatedCaller::Session(bound) => requested_by.session() == Some(bound),
        McpAuthenticatedCaller::Unproven => {
            owner_socket && matches!(requested_by, ProviderIdentity::Human { .. })
        }
    };
    if verified {
        return Ok(());
    }
    if *caller == McpAuthenticatedCaller::Unproven
        && let Some(refused) = router_started_session_error(
            McpEndpoint::Session,
            authenticator,
            requested_by.session().map(|session| &session.session_id),
            Some(operation_id),
        )
    {
        return Err(Box::new(refused));
    }
    Err(Box::new(structured_tool_error(serde_json::json!({
        "kind": "notAuthorized",
        "stage": "validation",
        "effect": "none",
        "message": "Close and Reopen require the local owner socket or the starting session's own bearer and matching requestedBy",
        "operationId": operation_id,
    }))))
}

pub(super) fn saved_state_refusal(
    kind: collaboration_protocol::ConversationOperationFailureKind,
    operation_id: Option<&OperationId>,
) -> CallToolResult {
    use collaboration_protocol::ConversationOperationFailureKind as Kind;
    let message = match kind {
        Kind::SessionClosed => "session closed — reopen explicitly before loading or prompting",
        Kind::SessionArchived => "session archived",
        _ => "session state unavailable",
    };
    structured_tool_error(
        serde_json::json!({"kind":kind,"stage":"admission","effect":"none","message":message,"operationId":operation_id}),
    )
}
