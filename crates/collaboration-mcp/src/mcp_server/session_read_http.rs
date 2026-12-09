//! The `/mcp/session` read tool intercept (`mac-cutover/DEL-15`, Lead decision G7).
//!
//! A `tools/call` for a session read tool is answered here, in front of the MCP library, so the
//! reply's hand-over to the HTTP body can run inside the revocation gate's lock. The listener's
//! own DNS-rebinding guard has already run. This intercept applies the library's other checks
//! to the calls it answers, with the library's answers: `Accept` must take both JSON and SSE
//! (406), `Content-Type` must be JSON (415), the body is bounded (413), and a present
//! `MCP-Protocol-Version` must be one the library knows (400). Every other request goes on to
//! the library untouched.

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use collaboration_protocol::McpEndpoint;
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ProtocolVersion};
use tokio_util::sync::CancellationToken;

use super::session_read_tools::{ReadCall, SERVED_READ_TOOLS, SessionReadServing, answer};
use crate::collaboration_api_router::CallAdmission;
use crate::session_read_admission::{SessionReadTool, VerifiedHttpCaller};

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
    if request.method() != Method::POST || request.uri().path() != McpEndpoint::Session.path() {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, intercept.max_request_body_bytes).await else {
        return payload_too_large(intercept.max_request_body_bytes);
    };
    let Some(call) = read_call(&bytes) else {
        return next
            .run(Request::from_parts(parts, Body::from(bytes)))
            .await;
    };
    if let Some(refusal) = transport_refusal(&parts.headers) {
        return refusal;
    }
    answer(
        serving,
        &intercept.application,
        call,
        parts.extensions.get::<VerifiedHttpCaller>(),
        parts.extensions.get::<CallAdmission>().cloned(),
        intercept.shutdown.child_token(),
    )
    .await
}

/// The read tool call `bytes` carries, if it is one this intercept answers.
fn read_call(bytes: &Bytes) -> Option<ReadCall> {
    let ClientJsonRpcMessage::Request(request) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let ClientRequest::CallToolRequest(call) = request.request else {
        return None;
    };
    let tool = SessionReadTool::named(call.params.name.as_ref())
        .filter(|tool| SERVED_READ_TOOLS.contains(tool))?;
    Some(ReadCall {
        id: request.id,
        tool,
        arguments: call
            .params
            .arguments
            .map_or(serde_json::Value::Null, serde_json::Value::Object),
    })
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
