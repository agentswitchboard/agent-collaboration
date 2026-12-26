//! `/mcp/connectors`: a session's calls to its workspace's shared MCP servers.
//!
//! `tools/list` and `tools/call` are answered here, in front of the MCP library, so what the
//! Portal answers passes unread: the library's types would drop fields they do not know. A call
//! is answered as a stream, because it can wait for a person and tells its progress meanwhile.
//! Every other request goes on to the library, which offers no tools of its own here.

use std::{
    collections::hash_map::RandomState,
    convert::Infallible,
    hash::BuildHasher as _,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderName, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use collaboration_contracts::{McpAuthenticatedCaller, McpTokenAuthOutcome};
use futures_util::{StreamExt as _, stream};
use serde_json::Value;
use switchboard_connector_relay::{
    CallingSession, ConnectorMethod, ConnectorRelay, ProgramRequest, RelayedMessages,
};
use tokio_util::sync::CancellationToken;

use super::session_read_http::{payload_too_large, transport_refusal};
use crate::{ProxyAuthority, session_read_admission::VerifiedHttpCaller};

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");

#[derive(Clone)]
pub(crate) struct ConnectorEndpoint {
    relay: ConnectorRelay,
    proxy_authority: Option<ProxyAuthority>,
    max_request_body_bytes: usize,
    shutdown: CancellationToken,
    running: RunningCalls,
}

impl ConnectorEndpoint {
    pub(crate) fn new(
        relay: ConnectorRelay,
        proxy_authority: Option<ProxyAuthority>,
        max_request_body_bytes: usize,
        shutdown: CancellationToken,
    ) -> Self {
        Self {
            relay,
            proxy_authority,
            max_request_body_bytes,
            shutdown,
            running: RunningCalls::default(),
        }
    }

    /// A Tailscale proxy reaches this same listener. It keeps the host its client named and
    /// says for whom it forwards.
    fn came_through_a_proxy(&self, headers: &HeaderMap) -> bool {
        headers.contains_key(FORWARDED_FOR)
            || headers
                .keys()
                .any(|name| name.as_str().starts_with("tailscale-"))
            || self.proxy_authority.as_ref().is_some_and(|authority| {
                headers.get(header::HOST).is_some_and(|host| {
                    host.as_bytes()
                        .eq_ignore_ascii_case(authority.authority().as_bytes())
                })
            })
    }
}

/// Answers connector requests of a session that its own bearer names, and of nobody else.
pub(crate) async fn serve_connectors(
    State(endpoint): State<ConnectorEndpoint>,
    request: Request,
    next: Next,
) -> Response {
    if endpoint.came_through_a_proxy(request.headers()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(caller) = request
        .extensions()
        .get::<VerifiedHttpCaller>()
        .and_then(calling_session)
    else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "Unauthorized",
        )
            .into_response();
    };
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, endpoint.max_request_body_bytes).await else {
        return payload_too_large(endpoint.max_request_body_bytes);
    };
    let message = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    let bearer = endpoint.running.bearer(&parts.headers);
    let Some(program) = ProgramRequest::read(&message) else {
        if let Some(id) = cancelled_request(&message) {
            endpoint.running.cancel(bearer, id);
        }
        return next
            .run(Request::from_parts(parts, Body::from(bytes)))
            .await;
    };
    if let Some(refusal) = transport_refusal(&parts.headers) {
        return refusal;
    }
    match program.method() {
        ConnectorMethod::ListTools => (
            [(header::CONTENT_TYPE, "application/json")],
            endpoint.relay.list_tools(&program).to_string(),
        )
            .into_response(),
        ConnectorMethod::CallTool { .. } => {
            let running = endpoint.running.begin(bearer, program.id().clone());
            let call = StreamedCall {
                messages: endpoint
                    .relay
                    .call(caller, program, endpoint.shutdown.clone()),
                running,
            };
            (
                [
                    (header::CONTENT_TYPE, "text/event-stream"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                Body::from_stream(stream::unfold(Some(call), StreamedCall::next)),
            )
                .into_response()
        }
    }
}

fn calling_session(caller: &VerifiedHttpCaller) -> Option<CallingSession> {
    match caller {
        VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Session(session)) => {
            Some(Box::pin(std::future::ready(Some(session.clone()))))
        }
        VerifiedHttpCaller::PendingAgent(pending) => {
            let pending = pending.clone();
            Some(Box::pin(async move {
                match pending.settle().await {
                    McpTokenAuthOutcome::Authenticated(session) => Some(session),
                    McpTokenAuthOutcome::Rejected | McpTokenAuthOutcome::AwaitingBind(_) => None,
                }
            }))
        }
        VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven)
        | VerifiedHttpCaller::Reader(_) => None,
    }
}

/// One call's answer on its way out. Dropping it closes the request at the Portal.
struct StreamedCall {
    messages: RelayedMessages,
    running: RunningCall,
}

impl StreamedCall {
    async fn next(call: Option<Self>) -> Option<(Result<Bytes, Infallible>, Option<Self>)> {
        let mut call = call?;
        tokio::select! {
            biased;
            () = call.running.cancelled.cancelled() => None,
            message = call.messages.next() => message.map(|message| (Ok(event(&message)), Some(call))),
        }
    }
}

fn event(message: &Value) -> Bytes {
    Bytes::from(format!("event: message\ndata: {message}\n\n"))
}

fn cancelled_request(message: &Value) -> Option<&Value> {
    (message.get("method")? == "notifications/cancelled")
        .then(|| message.get("params")?.get("requestId"))
        .flatten()
}

/// The calls being answered. A program that gives a call up may close its request, or keep it
/// open and only say so in a notification of its own.
#[derive(Clone, Default)]
struct RunningCalls {
    calls: Arc<Mutex<Vec<(u64, RequestOfBearer, CancellationToken)>>>,
    hasher: RandomState,
    last: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Clone, Debug, PartialEq)]
struct RequestOfBearer {
    /// A keyed digest; the bearer itself is not kept.
    bearer: u64,
    id: Value,
}

struct RunningCall {
    number: u64,
    calls: RunningCalls,
    cancelled: CancellationToken,
}

impl RunningCalls {
    fn bearer(&self, headers: &HeaderMap) -> u64 {
        self.hasher.hash_one(
            headers
                .get(header::AUTHORIZATION)
                .map(|value| value.as_bytes()),
        )
    }

    fn begin(&self, bearer: u64, id: Value) -> RunningCall {
        let number = self.last.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cancelled = CancellationToken::new();
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((number, RequestOfBearer { bearer, id }, cancelled.clone()));
        RunningCall {
            number,
            calls: self.clone(),
            cancelled,
        }
    }

    /// Ends the one call `id` can mean. Two clients of a session may count alike; then none is
    /// ended, because it could be the other's.
    fn cancel(&self, bearer: u64, id: &Value) {
        let calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let mut named = calls
            .iter()
            .filter(|(_, request, _)| request.bearer == bearer && request.id == *id);
        if let (Some((_, _, cancelled)), None) = (named.next(), named.next()) {
            cancelled.cancel();
        }
    }
}

impl Drop for RunningCall {
    fn drop(&mut self) {
        self.calls
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(number, _, _)| *number != self.number);
    }
}
