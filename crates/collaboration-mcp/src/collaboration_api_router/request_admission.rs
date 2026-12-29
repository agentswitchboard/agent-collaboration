use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rmcp::model::{
    CallToolResult, ClientJsonRpcMessage, ClientRequest, ErrorCode, ErrorData,
    ServerJsonRpcMessage, ServerResult,
};
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The largest request body a listener reads. The biggest tool arguments, message text and
/// a schedule package, are bounded at `MAX_CONTROL_FRAME_BYTES` (1 MiB) before their JSON
/// envelope and escaping, so 4 MiB leaves room without letting one request hold an
/// unbounded buffer. A shed request is read up to the same bound to name it in the overload
/// answer.
pub(super) const MAX_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Admission {
    pub(super) slots: Arc<Semaphore>,
    pub(super) overload: fn() -> CallToolResult,
}

/// A listener's request slot, shared by the request and the tool call it runs.
#[derive(Clone)]
pub(crate) struct CallAdmission {
    _permit: Arc<OwnedSemaphorePermit>,
}

/// Admits a request if this listener has capacity; otherwise answers it as `overloaded`
/// without running it.
///
/// A tower `ConcurrencyLimit` with `LoadShed` would shed the same requests, but its error
/// handler sees no request body, so it could not answer a shed tool call with a tool result
/// carrying that call's id. The slot is held until both the answer's headers are out and the
/// tool call has ended: a streamed (SSE) call keeps its share while it runs, and a reader
/// that stops reading the rest of the stream does not keep the slot after the call ends.
pub(super) async fn shed_past_capacity(
    State(admission): State<Admission>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Ok(permit) = Arc::clone(&admission.slots).try_acquire_owned() {
        let admitted = CallAdmission {
            _permit: Arc::new(permit),
        };
        request.extensions_mut().insert(admitted.clone());
        let response = next.run(request).await;
        drop(admitted);
        return response;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_REQUEST_BODY_BYTES).await else {
        return overloaded_http_response();
    };
    match serde_json::from_slice::<ClientJsonRpcMessage>(&bytes) {
        Ok(ClientJsonRpcMessage::Request(request)) => {
            let message = match request.request {
                ClientRequest::CallToolRequest(_) => ServerJsonRpcMessage::response(
                    ServerResult::CallToolResult((admission.overload)()),
                    request.id,
                ),
                _ => ServerJsonRpcMessage::error(overloaded_error(), Some(request.id)),
            };
            json_message_response(&message)
        }
        // Notifications and responses carry no work to shed.
        Ok(_) => next_with_body(parts, bytes, next).await,
        Err(_) => overloaded_http_response(),
    }
}

async fn next_with_body(parts: axum::http::request::Parts, bytes: Bytes, next: Next) -> Response {
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

pub(super) const OVERLOADED_MESSAGE: &str = "Request capacity exceeded; this request was not run. Retry the same operation identity when capacity is available.";

fn overloaded_error() -> ErrorData {
    ErrorData::new(
        ErrorCode(-32050),
        OVERLOADED_MESSAGE,
        Some(
            serde_json::json!({"kind":"overloaded","stage":"admission","message":OVERLOADED_MESSAGE}),
        ),
    )
}

pub(super) fn json_message_response(message: &ServerJsonRpcMessage) -> Response {
    match serde_json::to_vec(message) {
        Ok(body) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response(),
        Err(_) => overloaded_http_response(),
    }
}

pub(super) fn overloaded_http_response() -> Response {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        OVERLOADED_MESSAGE,
    )
        .into_response()
}
