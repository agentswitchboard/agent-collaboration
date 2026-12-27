//! The collaboration API: three stateless MCP endpoints (R17), `/mcp/session`,
//! `/mcp/coordination` and `/mcp/workspace`, each serving only its group's tools, and
//! `/mcp/connectors`, which relays to the workspace's Portal, mounted on one
//! axum router and served on whichever listener the Host hands it. Nothing is served at `/mcp`.
//! Every call stands alone: there is no session manager and no connection state, and each
//! listener sheds load past its one request limit, shared by its three endpoints. A connector
//! call can wait an hour for a person, so it takes no place in that limit.
use crate::mcp_server::{CollaborationMcpServer, ConnectorEndpoint, ToolSurface, serve_connectors};
use crate::native_schema_definitions::NativeSchemaDefinitions;
use crate::tool_call_registry::ToolCallRegistry;
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use collaboration_contracts::SessionMcpTokenAuthenticator;
use collaboration_protocol::McpEndpoint;
use collaboration_service::CollaborationApplication;
use rmcp::{
    model::{
        CallToolResult, ClientJsonRpcMessage, ClientRequest, ErrorCode, ErrorData,
        ServerJsonRpcMessage, ServerResult,
    },
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use std::{io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

mod pending_bearer_settlement;

/// How many requests one listener runs at once before shedding the rest.
pub const DEFAULT_CONCURRENT_REQUESTS: usize = 64;
/// Bound bearer waits separately so a slow bind cannot consume dispatch slots.
pub const DEFAULT_PENDING_BEARER_WAITERS: usize = 64;
/// How long shutdown lets running tool calls finish on their own after it cancels them.
const CALL_GRACE: Duration = Duration::from_secs(10);
/// How long shutdown waits for aborted calls' connections and tasks to end.
const ABORTED_CALL_DRAIN: Duration = Duration::from_secs(2);
/// The largest request body a listener reads. The biggest tool arguments, message text and
/// a schedule package, are bounded at `MAX_CONTROL_FRAME_BYTES` (1 MiB) before their JSON
/// envelope and escaping, so 4 MiB leaves room without letting one request hold an
/// unbounded buffer. A shed request is read up to the same bound to name it in the overload
/// answer.
const MAX_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;

/// What every listener's copy of the collaboration API serves from.
#[derive(Clone)]
pub struct CollaborationApiConfig {
    pub application: CollaborationApplication,
    /// The service directory, where the carrier sockets the conversation and observation
    /// tools open live.
    pub service_directory: PathBuf,
    /// Codex native schema definitions that tool schemas' native references bind to.
    pub native_definitions: Option<NativeSchemaDefinitions>,
    /// Asked at each MCP initialize whether the running Router's executable was replaced.
    pub router_executable_check: Arc<dyn crate::RouterExecutableCheck>,
    /// Optional per-session Hop 1 MCP bearer token authenticator.
    pub mcp_token_authenticator: Option<Arc<dyn SessionMcpTokenAuthenticator>>,
    /// The session read tools: what read credentials (workspace tickets, local owner proofs)
    /// are checked against and the reader that answers them. Without it the listener takes no
    /// read credential and serves no read tool.
    pub session_read: Option<crate::SessionReadServing>,
    /// Relays connector calls to the workspace's Portal. Without it, and on every listener but
    /// the loopback one, `/mcp/connectors` is not served.
    pub connectors: Option<switchboard_connector_relay::ConnectorRelay>,
    /// Requests one listener runs at once; requests beyond it are shed as `overloaded`.
    pub concurrent_requests: usize,
    /// Cancelling it cancels every in-flight tool call and stops every listener.
    pub shutdown: CancellationToken,
}

/// The listener a router copy is served on, which decides the origins it accepts and whom it
/// believes.
#[derive(Clone, Debug)]
pub enum CollaborationApiListener {
    /// Localhost TCP, for the models on this Mac; browsers on this machine may only use this
    /// exact origin. It believes a chat admitted on this Mac that names itself.
    LoopbackTcp {
        allow_switchboard_ticket: bool,
        address: SocketAddr,
    },
    /// Localhost TCP that only a private proxy (Tailscale Serve) forwards other devices' calls
    /// to, under `proxy_authority`. It believes only credentials.
    ProxiedLoopbackTcp {
        allow_switchboard_ticket: bool,
        address: SocketAddr,
        proxy_authority: crate::ProxyAuthority,
    },
    /// The owner-only Unix socket, for the CLIs; no browser origin is accepted.
    UnixSocket,
    DaemonMcpUnixSocket,
}

/// Whom a listener believes without a credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ListenerTrust {
    /// The owner-only socket: its callers act for this Mac's owner, and an admitted chat that
    /// names itself is believed.
    OwnerSocket,
    /// The local model listener: an admitted chat that names itself is believed.
    AdmittedChats,
    /// Calls can come from elsewhere: nobody is believed.
    CredentialsOnly,
}

impl ListenerTrust {
    const fn of(listener: &CollaborationApiListener) -> Self {
        match listener {
            CollaborationApiListener::UnixSocket => Self::OwnerSocket,
            CollaborationApiListener::LoopbackTcp { .. } => Self::AdmittedChats,
            CollaborationApiListener::ProxiedLoopbackTcp { .. }
            | CollaborationApiListener::DaemonMcpUnixSocket => Self::CredentialsOnly,
        }
    }

    /// Connectors are for the models on this Mac: neither the CLIs' sockets nor the listener
    /// other devices' calls arrive on serve them.
    const fn serves_connectors(self) -> bool {
        matches!(self, Self::AdmittedChats)
    }

    /// Whom `/mcp/connectors` believes without a credential: nobody. It acts with the session's
    /// own rights at the workspace's Portal, so a chat that only names itself is refused.
    const fn on_connectors(self) -> Self {
        match self {
            Self::OwnerSocket | Self::AdmittedChats | Self::CredentialsOnly => {
                Self::CredentialsOnly
            }
        }
    }

    pub(crate) const fn is_owner_socket(self) -> bool {
        matches!(self, Self::OwnerSocket)
    }

    pub(crate) const fn believes_admitted_chats(self) -> bool {
        matches!(self, Self::OwnerSocket | Self::AdmittedChats)
    }
}

/// One listener's copy of the collaboration API, ready to serve.
pub struct CollaborationApiRouter {
    router: Router,
    tool_calls: ToolCallRegistry,
    call_grace: Duration,
}

impl CollaborationApiRouter {
    /// The tool calls this copy runs, to count them.
    #[cfg(test)]
    pub(crate) fn tool_calls(&self) -> ToolCallRegistry {
        self.tool_calls.clone()
    }

    /// The same copy with a shorter shutdown grace period.
    #[cfg(test)]
    pub(crate) fn with_call_grace(mut self, grace: Duration) -> Self {
        self.call_grace = grace;
        self
    }
}

/// Builds one listener's copy of the stateless collaboration API.
#[must_use]
pub fn collaboration_api_router(
    config: &CollaborationApiConfig,
    listener: CollaborationApiListener,
) -> CollaborationApiRouter {
    collaboration_api_router_with_pending_waiters(config, listener, DEFAULT_PENDING_BEARER_WAITERS)
}

pub(crate) fn collaboration_api_router_with_pending_waiters(
    config: &CollaborationApiConfig,
    listener: CollaborationApiListener,
    pending_waiters: usize,
) -> CollaborationApiRouter {
    let mut service_config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(MAX_REQUEST_BODY_BYTES)
        .with_cancellation_token(config.shutdown.child_token());
    let daemon = matches!(listener, CollaborationApiListener::DaemonMcpUnixSocket);
    let allow_ticket = !matches!(
        listener,
        CollaborationApiListener::LoopbackTcp {
            allow_switchboard_ticket: false,
            ..
        } | CollaborationApiListener::ProxiedLoopbackTcp {
            allow_switchboard_ticket: false,
            ..
        }
    );
    let trust = ListenerTrust::of(&listener);
    let proxy_authority = match &listener {
        CollaborationApiListener::ProxiedLoopbackTcp {
            proxy_authority, ..
        } => Some(proxy_authority.clone()),
        CollaborationApiListener::LoopbackTcp { .. }
        | CollaborationApiListener::UnixSocket
        | CollaborationApiListener::DaemonMcpUnixSocket => None,
    };
    let connectors = config
        .connectors
        .clone()
        .filter(|_| trust.serves_connectors())
        .map(|relay| {
            ConnectorEndpoint::new(relay, MAX_REQUEST_BODY_BYTES, config.shutdown.clone())
        });
    service_config = match listener {
        CollaborationApiListener::LoopbackTcp { address, .. }
        | CollaborationApiListener::ProxiedLoopbackTcp { address, .. } => {
            let mut hosts = vec![address.ip().to_string(), "localhost".to_owned()];
            if let Some(authority) = &proxy_authority {
                hosts.push(authority.authority());
            }
            service_config
                .with_allowed_hosts(hosts)
                .with_allowed_origins([
                    format!("http://{address}"),
                    format!("http://localhost:{}", address.port()),
                ])
                .enforce_origin_validation()
        }
        CollaborationApiListener::DaemonMcpUnixSocket => service_config
            .with_allowed_hosts(["localhost".to_owned()])
            .enforce_origin_validation(),
        CollaborationApiListener::UnixSocket => service_config.enforce_origin_validation(),
    };
    let tool_calls = ToolCallRegistry::new(config.shutdown.clone());
    let mut router = Router::new();
    for endpoint in McpEndpoint::WITH_ROUTER_TOOLS {
        if daemon && endpoint != McpEndpoint::Session {
            continue;
        }
        router = router.route_service(
            endpoint.path(),
            endpoint_service(config, endpoint, service_config.clone(), &tool_calls, trust),
        );
    }
    let admission = Arc::new(Semaphore::new(if daemon {
        32
    } else {
        config.concurrent_requests
    }));
    // The listener's own DNS-rebinding check runs before credentials, capacity, the session
    // read handler and the MCP library, from the same lists the library is given.
    let origin_policy = crate::request_origin_guard::RequestOriginPolicy::new(
        &service_config.allowed_hosts,
        &service_config.allowed_origins,
    );
    let connector_routes = match connectors {
        Some(endpoint) => Router::new()
            .route_service(
                McpEndpoint::Connectors.path(),
                endpoint_service(
                    config,
                    McpEndpoint::Connectors,
                    service_config,
                    &tool_calls,
                    trust.on_connectors(),
                ),
            )
            .layer(middleware::from_fn_with_state(endpoint, serve_connectors)),
        None => Router::new(),
    };
    let mut router = router
        .layer(middleware::from_fn_with_state(
            crate::mcp_server::SessionReadIntercept {
                serving: config.session_read.clone(),
                application: config.application.clone(),
                max_request_body_bytes: MAX_REQUEST_BODY_BYTES,
                shutdown: config.shutdown.clone(),
            },
            crate::mcp_server::serve_session_reads,
        ))
        .layer(middleware::from_fn_with_state(
            admission,
            shed_past_capacity,
        ))
        .layer(middleware::from_fn_with_state(
            pending_bearer_settlement::PendingBearerSettlement {
                waiters: Arc::new(Semaphore::new(pending_waiters)),
                tool_calls: tool_calls.clone(),
                serves_session_reads: config.session_read.is_some(),
                serves_session_commands: config
                    .session_read
                    .as_ref()
                    .is_some_and(|s| s.commands.is_some()),
            },
            pending_bearer_settlement::settle_pending_agent_tool_call,
        ))
        // Joined here: under the caller checks, and beside the shared request limit.
        .merge(connector_routes)
        .layer(middleware::from_fn_with_state(
            CallerCredentials {
                daemon,
                allow_ticket,
                agent_tokens: config.mcp_token_authenticator.clone(),
                read_admission: config
                    .session_read
                    .as_ref()
                    .map(|serving| serving.admission.clone()),
            },
            authenticate_mcp_caller,
        ))
        .layer(middleware::from_fn_with_state(
            origin_policy,
            crate::request_origin_guard::guard_request_origin,
        ));
    if daemon {
        router = router.layer(middleware::from_fn(daemon_session_only));
    }
    if let Some(authority) = proxy_authority.filter(|authority| authority.https_port().get() == 443)
    {
        router = router.layer(middleware::from_fn_with_state(
            authority,
            crate::proxy_authority::normalize_default_https_host,
        ));
    }
    CollaborationApiRouter {
        router,
        tool_calls,
        call_grace: CALL_GRACE,
    }
}

/// One endpoint's stateless MCP service: its copies serve only that endpoint's tools, and its
/// calls run in the listener's one registry, so the listener's shutdown stops all of them.
fn endpoint_service(
    config: &CollaborationApiConfig,
    endpoint: McpEndpoint,
    service_config: StreamableHttpServerConfig,
    tool_calls: &ToolCallRegistry,
    trust: ListenerTrust,
) -> StreamableHttpService<CollaborationMcpServer, NeverSessionManager> {
    let server_config = config.clone();
    let server_tool_calls = tool_calls.clone();
    let surface = Arc::new(ToolSurface::new(
        endpoint,
        config.native_definitions.as_ref(),
    ));
    StreamableHttpService::new(
        move || {
            Ok(CollaborationMcpServer::new(
                &server_config,
                Arc::clone(&surface),
                server_tool_calls.clone(),
                trust,
            ))
        },
        Arc::new(NeverSessionManager::default()),
        service_config,
    )
}

/// Serves one listener's copy until `shutdown` is cancelled, then stops its calls: they see
/// the cancellation and get a grace period to finish, the rest are aborted, and the listener
/// returns only once no call is running, so no call outlives it.
pub async fn serve_collaboration_api<TListener>(
    listener: TListener,
    api: CollaborationApiRouter,
    shutdown: CancellationToken,
) -> io::Result<()>
where
    TListener: axum::serve::Listener,
    TListener::Addr: std::fmt::Debug,
{
    let CollaborationApiRouter {
        router,
        tool_calls,
        call_grace,
        ..
    } = api;
    let serving = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .into_future();
    let mut serving = std::pin::pin!(serving);
    let served = tokio::select! {
        served = &mut serving => served,
        () = shutdown.cancelled() => {
            match tokio::time::timeout(call_grace, &mut serving).await {
                Ok(served) => served,
                Err(_) => {
                    tool_calls.abort_all();
                    tokio::time::timeout(ABORTED_CALL_DRAIN, &mut serving)
                        .await
                        .unwrap_or_else(|_| Err(not_stopped("connections")))
                }
            }
        }
    };
    // A call whose caller has gone can still be running after its connection closed.
    if tokio::time::timeout(call_grace, tool_calls.ended())
        .await
        .is_err()
    {
        tool_calls.abort_all();
        tokio::time::timeout(ABORTED_CALL_DRAIN, tool_calls.ended())
            .await
            .map_err(|_| not_stopped("tool calls"))?;
    }
    served
}

fn not_stopped(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("collaboration API {what} did not stop after their calls were aborted"),
    )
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
async fn shed_past_capacity(
    State(admission): State<Arc<Semaphore>>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Ok(permit) = Arc::clone(&admission).try_acquire_owned() {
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
                    ServerResult::CallToolResult(overloaded_tool_result()),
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

const OVERLOADED_MESSAGE: &str = "Request capacity exceeded; this request was not run. Retry the same operation identity when capacity is available.";

/// The typed tool error a shed tool call receives.
fn overloaded_tool_result() -> CallToolResult {
    crate::mcp_server::structured_tool_error(serde_json::json!({
        "kind": "overloaded",
        "stage": "admission",
        "effect": "none",
        "message": OVERLOADED_MESSAGE,
    }))
}

fn overloaded_error() -> ErrorData {
    ErrorData::new(
        ErrorCode(-32050),
        OVERLOADED_MESSAGE,
        Some(
            serde_json::json!({"kind":"overloaded","stage":"admission","message":OVERLOADED_MESSAGE}),
        ),
    )
}

fn json_message_response(message: &ServerJsonRpcMessage) -> Response {
    match serde_json::to_vec(message) {
        Ok(body) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response(),
        Err(_) => overloaded_http_response(),
    }
}

fn overloaded_http_response() -> Response {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        OVERLOADED_MESSAGE,
    )
        .into_response()
}

/// What a listener checks a request's one credential against.
#[derive(Clone)]
struct CallerCredentials {
    daemon: bool,
    allow_ticket: bool,
    agent_tokens: Option<Arc<dyn SessionMcpTokenAuthenticator>>,
    read_admission: Option<crate::SessionReadAdmission>,
}

/// Verifies the request's one credential before request admission or tool dispatch (see
/// [`crate::session_read_admission`]). A Hop 1 `Bearer` token that is unknown or revoked,
/// a duplicated header, or a scheme the listener does not take fails closed with HTTP
/// `401 Unauthorized`. A Hop 1 token whose creation has not settled can discover tools;
/// agent tool dispatch waits until the token is bound or revoked. A refused read credential
/// receives the session tools' typed refusal. Absent headers proceed as `Unproven`.
async fn authenticate_mcp_caller(
    State(credentials): State<CallerCredentials>,
    mut request: Request,
    next: Next,
) -> Response {
    if crate::session_read_admission::check_listener_credentials(
        request.headers(),
        credentials.daemon,
        credentials.allow_ticket,
    )
    .is_err()
    {
        return unauthorized_http_response();
    }
    let Ok(caller) = crate::session_read_admission::verify_request_credentials(
        request.headers(),
        credentials.agent_tokens.as_ref(),
        credentials.read_admission.as_ref(),
    )
    .await
    else {
        return unauthorized_http_response();
    };
    if credentials.daemon
        && !matches!(
            &caller,
            crate::session_read_admission::VerifiedHttpCaller::Reader(
                crate::session_read_admission::ReadCaller::PersonReadTicket(_)
            )
        )
    {
        return unauthorized_http_response();
    }
    request.extensions_mut().insert(caller);
    next.run(request).await
}

fn unauthorized_http_response() -> Response {
    (
        axum::http::StatusCode::UNAUTHORIZED,
        [(axum::http::header::WWW_AUTHENTICATE, "Bearer")],
        "Unauthorized",
    )
        .into_response()
}

async fn daemon_session_only(request: Request, next: Next) -> Response {
    use axum::http::{HeaderValue, Method, StatusCode, header};
    let mut response = if request.uri().path() != McpEndpoint::Session.path() {
        StatusCode::NOT_FOUND.into_response()
    } else if !matches!(*request.method(), Method::POST | Method::DELETE) {
        StatusCode::METHOD_NOT_ALLOWED.into_response()
    } else if request.headers().contains_key(header::ORIGIN) {
        StatusCode::FORBIDDEN.into_response()
    } else {
        next.run(request).await
    };
    // Each connection gets its own authentication and header deadline. A POST's
    // streaming body still lasts until the follow ends.
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}
