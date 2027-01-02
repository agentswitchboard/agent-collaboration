//! The `/mcp/session` read and command tool intercept (`mac-cutover/DEL-15`, Lead decision G7;
//! `mac-cutover/DEL-16`).
//!
//! A `tools/call` for a session read tool is answered here, in front of the MCP library, so the
//! reply's hand-over to the HTTP body can run inside the revocation gate's lock. A session
//! command tool call is answered here too, while the Router serves its command owner, so it
//! takes exactly the read tools' callers and never the agent tools' path. The listener's
//! own DNS-rebinding guard has already run. This intercept applies the library's other checks
//! to the calls it answers, with the library's answers: `Accept` must take both JSON and SSE
//! (406), `Content-Type` must be JSON (415), the body is bounded (413), and a present
//! `MCP-Protocol-Version` must be one the library knows (400). A read caller's `DELETE` that
//! names its MCP session closes that reader and its pins (204; Reviewer R2 F1). Every other
//! request goes on to the library untouched.

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use collaboration_protocol::McpEndpoint;
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ProtocolVersion};
use switchboard_session_calls::ReadContractVersion;
use switchboard_session_command_service::SessionCommandService;
use tokio_util::sync::CancellationToken;

use super::read_connection_pool::{McpSessionId, ReaderKey};
use super::session_command_tools::{CommandCall, SessionCommandTool, answer_command};
use super::session_read_tools::{ReadCall, SERVED_READ_TOOLS, SessionReadServing, answer};
use crate::collaboration_api_router::CallAdmission;
use crate::session_read_admission::{SessionReadTool, VerifiedHttpCaller};

/// The MCP session header a client names its session with.
const MCP_SESSION_ID: &str = "mcp-session-id";

/// What the intercept serves from.
#[derive(Clone)]
pub(crate) struct SessionReadIntercept {
    pub(crate) serving: Option<SessionReadServing>,
    /// The Router's conversation operations, which run an admitted load.
    pub(crate) application: collaboration_service::CollaborationApplication,
    pub(crate) max_request_body_bytes: usize,
    pub(crate) shutdown: CancellationToken,
}

/// Answers session read tool calls on `/mcp/session`; passes everything else on.
pub(crate) async fn serve_session_reads(
    State(intercept): State<SessionReadIntercept>,
    request: Request,
    next: Next,
) -> Response {
    let Some(serving) = intercept.serving.as_ref() else {
        return next.run(request).await;
    };
    if request.uri().path() != McpEndpoint::Session.path() {
        return next.run(request).await;
    }
    let mcp_session = mcp_session_id(request.headers());
    if request.method() == Method::DELETE {
        let reader = match request.extensions().get::<VerifiedHttpCaller>() {
            Some(VerifiedHttpCaller::Reader(reader)) => reader,
            _ => return next.run(request).await,
        };
        let Some(mcp_session) = mcp_session else {
            return next.run(request).await;
        };
        // A credential that no longer admits closes nothing and learns nothing either way.
        if let Some(principal) = reader.principal_for(SessionReadTool::Page) {
            serving
                .readers
                .close(&ReaderKey::new(principal, Some(mcp_session)));
        }
        return StatusCode::NO_CONTENT.into_response();
    }
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, intercept.max_request_body_bytes).await else {
        return payload_too_large(intercept.max_request_body_bytes);
    };
    let Some(call) = intercepted_call(parts.uri.path(), &bytes, serving.commands.as_ref()) else {
        return next
            .run(Request::from_parts(parts, Body::from(bytes)))
            .await;
    };
    if let Some(refusal) = transport_refusal(&parts.headers) {
        return refusal;
    }
    // Both tool families enter here, before a reader, session, or receipt is looked up.
    let (id, arguments) = match &call {
        InterceptedCall::Read(call) => (&call.id, &call.arguments),
        InterceptedCall::Command { call, .. } => (&call.id, &call.arguments),
    };
    let requires_v2 = matches!(
        &call,
        InterceptedCall::Command { call, .. } if matches!(
            call.tool,
            SessionCommandTool::SideFork | SessionCommandTool::SideKeep | SessionCommandTool::SideDispose | SessionCommandTool::SideStatus | SessionCommandTool::SideQuestion
                | SessionCommandTool::SideQuestionCancel
                | SessionCommandTool::SideQuestionStatus
                | SessionCommandTool::FilesFind
                | SessionCommandTool::Capabilities
                | SessionCommandTool::StartOptions
                | SessionCommandTool::ChangeSettings
        )
    );
    let requires_v3 = matches!(
        &call,
        InterceptedCall::Command { call, .. } if matches!(
            call.tool, SessionCommandTool::AccountOptions | SessionCommandTool::AccountSwitch
        )
    );
    let supplied = arguments.get("readVersion");
    let version = supplied
        .and_then(serde_json::Value::as_u64)
        .and_then(|raw| ReadContractVersion::try_from(raw).ok());
    if (requires_v3 && !version.is_some_and(ReadContractVersion::supports_v3))
        || (requires_v2 && !version.is_some_and(ReadContractVersion::supports_v2))
        || (supplied.is_some() && !version.is_some_and(ReadContractVersion::is_served))
    {
        return axum::Json(serde_json::json!({
            "jsonrpc": "2.0", "id": id,
            "error": {"code": -32602, "message": format!("send readVersion {}", if requires_v3 { ReadContractVersion::V3 } else { ReadContractVersion::SERVED }.get())}
        }))
        .into_response();
    }
    let caller = parts.extensions.get::<VerifiedHttpCaller>();
    match call {
        InterceptedCall::Read(call) => {
            answer(
                serving,
                &intercept.application,
                call,
                caller,
                mcp_session,
                parts.extensions.get::<CallAdmission>().cloned(),
                intercept.shutdown.child_token(),
            )
            .await
        }
        InterceptedCall::Command { call, commands } => {
            // The listener's request slot belongs to the call until it has answered.
            let _admission = parts.extensions.get::<CallAdmission>().cloned();
            answer_command(commands, serving.readers.machine_id(), call, caller).await
        }
    }
}

/// A `tools/call` this intercept answers.
enum InterceptedCall<'serving> {
    Read(ReadCall),
    Command {
        call: CommandCall,
        commands: &'serving SessionCommandService,
    },
}

pub(crate) fn is_intercepted_session_tool_call(
    path: &str,
    name: &str,
    serves_reads: bool,
    serves_commands: bool,
) -> bool {
    path == McpEndpoint::Session.path()
        && serves_reads
        && (SessionReadTool::named(name).is_some_and(|tool| SERVED_READ_TOOLS.contains(&tool))
            || (serves_commands && SessionCommandTool::named(name).is_some()))
}

/// The session read or command tool call `bytes` carries, if it is one this intercept answers:
/// a command tool call only while the Router serves `commands`.
fn intercepted_call<'serving>(
    path: &str,
    bytes: &Bytes,
    commands: Option<&'serving SessionCommandService>,
) -> Option<InterceptedCall<'serving>> {
    let ClientJsonRpcMessage::Request(request) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let ClientRequest::CallToolRequest(call) = request.request else {
        return None;
    };
    let name = call.params.name.as_ref();
    if !is_intercepted_session_tool_call(path, name, true, commands.is_some()) {
        return None;
    }
    let arguments = call
        .params
        .arguments
        .map_or(serde_json::Value::Null, serde_json::Value::Object);
    if let Some(tool) = SessionReadTool::named(name) {
        return Some(InterceptedCall::Read(ReadCall {
            id: request.id,
            tool,
            arguments,
        }));
    }
    let tool = SessionCommandTool::named(name)?;
    Some(InterceptedCall::Command {
        call: CommandCall {
            id: request.id,
            tool,
            arguments,
        },
        commands: commands?,
    })
}

/// The MCP session the client named, when it named exactly one valid one.
fn mcp_session_id(headers: &HeaderMap) -> Option<McpSessionId> {
    let mut values = headers.get_all(MCP_SESSION_ID).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    McpSessionId::parse(value.as_bytes())
}

/// The library's transport answers for a call this intercept would otherwise serve.
fn transport_refusal(headers: &HeaderMap) -> Option<Response> {
    if !accepts_json_and_sse(headers) {
        return Some(
            (
                StatusCode::NOT_ACCEPTABLE,
                "Not Acceptable: Client must accept both application/json and text/event-stream",
            )
                .into_response(),
        );
    }
    let json_body = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("application/json"));
    if !json_body {
        return Some(
            (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Unsupported Media Type: Content-Type must be application/json",
            )
                .into_response(),
        );
    }
    let version = headers.get("mcp-protocol-version")?;
    let Ok(version) = version.to_str() else {
        return Some(
            (
                StatusCode::BAD_REQUEST,
                "Bad Request: Invalid MCP-Protocol-Version header encoding",
            )
                .into_response(),
        );
    };
    (!ProtocolVersion::KNOWN_VERSIONS
        .iter()
        .any(|known| known.as_str() == version))
    .then(|| {
        (
            StatusCode::BAD_REQUEST,
            format!("Bad Request: Unsupported MCP-Protocol-Version: {version}"),
        )
            .into_response()
    })
}

fn accepts_json_and_sse(headers: &HeaderMap) -> bool {
    let mut json = false;
    let mut sse = false;
    for value in headers.get_all(header::ACCEPT) {
        let Ok(value) = value.to_str() else { continue };
        for entry in value.split(',') {
            let mut parameters = entry.split(';');
            let essence = parameters.next().unwrap_or_default().trim();
            let excluded = parameters.any(|parameter| {
                parameter.split_once('=').is_some_and(|(name, weight)| {
                    name.trim().eq_ignore_ascii_case("q") && zero_weight(weight.trim())
                })
            });
            if excluded {
                continue;
            }
            json |= essence.eq_ignore_ascii_case("application/json");
            sse |= essence.eq_ignore_ascii_case("text/event-stream");
        }
    }
    json && sse
}

/// An explicit zero weight excludes a media range; a malformed weight does not (RFC 9110).
fn zero_weight(weight: &str) -> bool {
    let (whole, fraction) = weight.split_once('.').unwrap_or((weight, ""));
    fraction.len() <= 3
        && fraction.bytes().all(|digit| digit.is_ascii_digit())
        && whole == "0"
        && fraction.bytes().all(|digit| digit == b'0')
}

fn payload_too_large(max_bytes: usize) -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("Payload Too Large: request body exceeds {max_bytes} bytes"),
    )
        .into_response()
}
