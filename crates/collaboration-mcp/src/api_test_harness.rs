//! Serves the real collaboration API on real listeners for tests, and calls it the way models
//! do over localhost TCP and the CLIs will over the Unix socket.
use crate::tool_call_registry::ToolCallRegistry;
use crate::{
    CollaborationApiConfig, CollaborationApiListener, DEFAULT_CONCURRENT_REQUESTS,
    collaboration_api_router, serve_collaboration_api,
};
use collaboration_protocol::{McpEndpoint, RouterExecutableRelation};
use collaboration_runtime::ManifestPublication;
use collaboration_service::ApplicationFixture;
use collaboration_service::CollaborationApplication;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt as _,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, UnixSocketHttpClient,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, UnixListener},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub(crate) const TEST_SERVICE_ID: &str = "00000000-0000-4000-8000-000000000001";
pub(crate) const TEST_SERVICE_EPOCH: &str = "00000000-0000-4000-8000-000000000002";
pub(crate) const TEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// Installs the process TLS provider, as the Host's entry does before any client:
/// the served API and its test clients build reqwest clients, which need it.
pub(crate) fn install_tls_provider() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
}

/// A Router identity with no stores; tests add the stores their operations need.
pub(crate) fn test_identity() -> ApplicationFixture {
    install_tls_provider();
    ApplicationFixture::new(TEST_SERVICE_ID, TEST_SERVICE_EPOCH).expect("test service identity")
}

/// The configuration a Host would hand every listener, over `application`.
pub(crate) fn api_config(
    application: CollaborationApplication,
    service_directory: &Path,
) -> CollaborationApiConfig {
    install_tls_provider();
    CollaborationApiConfig {
        application,
        service_directory: service_directory.to_owned(),
        native_definitions: None,
        router_executable_check: std::sync::Arc::new(crate::FixedRouterExecutableRelation(
            RouterExecutableRelation::Match,
        )),
        mcp_token_authenticator: None,
        connectors: None,
        session_read: None,
        concurrent_requests: DEFAULT_CONCURRENT_REQUESTS,
        shutdown: CancellationToken::new(),
    }
}

enum ServedEndpoint {
    LoopbackTcp(SocketAddr),
    UnixSocket(PathBuf),
}

/// One listener serving the API until stopped.
pub(crate) struct ServedApi {
    endpoint: ServedEndpoint,
    http_client: reqwest::Client,
    shutdown: CancellationToken,
    tool_calls: ToolCallRegistry,
    task: JoinHandle<io::Result<()>>,
    publication: Option<ManifestPublication>,
    readiness_proof: Option<crate::ReadinessProof>,
}

impl ServedApi {
    pub(crate) fn readiness_proof(&self) -> Option<&crate::ReadinessProof> {
        self.readiness_proof.as_ref()
    }
    pub(crate) async fn tcp(config: &CollaborationApiConfig) -> Self {
        Self::tcp_at(config, "127.0.0.1:0").await
    }

    pub(crate) async fn tcp_at(config: &CollaborationApiConfig, address: &str) -> Self {
        Self::tcp_with(config, address, None).await
    }

    /// Serves on loopback TCP with a shutdown grace period short enough for a test.
    pub(crate) async fn tcp_with_call_grace(
        config: &CollaborationApiConfig,
        grace: Duration,
    ) -> Self {
        Self::tcp_with(config, "127.0.0.1:0", Some(grace)).await
    }

    async fn tcp_with(
        config: &CollaborationApiConfig,
        address: &str,
        grace: Option<Duration>,
    ) -> Self {
        Self::tcp_with_proxy_authority(config, address, grace, None).await
    }

    pub(crate) async fn tcp_with_proxy_authority(
        config: &CollaborationApiConfig,
        address: &str,
        grace: Option<Duration>,
        proxy_authority: Option<crate::ProxyAuthority>,
    ) -> Self {
        Self::tcp_with_limits(
            config,
            address,
            grace,
            proxy_authority,
            crate::collaboration_api_router::DEFAULT_PENDING_BEARER_WAITERS,
            None,
        )
        .await
    }

    pub(crate) async fn tcp_with_pending_waiters(
        config: &CollaborationApiConfig,
        limit: usize,
    ) -> Self {
        Self::tcp_with_limits(config, "127.0.0.1:0", None, None, limit, None).await
    }

    /// Serves as the Host serves the listener for this Mac, with `callers` telling who asks.
    pub(crate) async fn tcp_with_local_callers(
        config: &CollaborationApiConfig,
        callers: crate::LocalCallers,
        proxy_authority: Option<crate::ProxyAuthority>,
    ) -> Self {
        let limit = crate::collaboration_api_router::DEFAULT_PENDING_BEARER_WAITERS;
        let address = "127.0.0.1:0";
        Self::tcp_with_limits(config, address, None, proxy_authority, limit, Some(callers)).await
    }

    async fn tcp_with_limits(
        config: &CollaborationApiConfig,
        address: &str,
        grace: Option<Duration>,
        proxy_authority: Option<crate::ProxyAuthority>,
        limit: usize,
        callers: Option<crate::LocalCallers>,
    ) -> Self {
        let listener = TcpListener::bind(address).await.expect("bind loopback TCP");
        let address = listener.local_addr().expect("loopback address");
        let readiness_proof = proxy_authority
            .as_ref()
            .map(|_| crate::ReadinessProof::from_random_bytes([0x5a; 32]));
        let mut api =
            crate::collaboration_api_router::collaboration_api_router_with_pending_waiters(
                config,
                match proxy_authority {
                    Some(proxy_authority) => CollaborationApiListener::ProxiedLoopbackTcp {
                        allow_switchboard_ticket: true,
                        address,
                        proxy_authority,
                        readiness_proof: readiness_proof.clone(),
                    },
                    None => CollaborationApiListener::LoopbackTcp {
                        allow_switchboard_ticket: true,
                        address,
                    },
                },
                limit,
            );
        if let Some(grace) = grace {
            api = api.with_call_grace(grace);
        }
        let tool_calls = api.tool_calls();
        let shutdown = config.shutdown.clone();
        let task = match callers {
            Some(callers) => tokio::spawn(crate::serve_local_collaboration_api(
                listener, api, callers, shutdown,
            )),
            None => tokio::spawn(serve_collaboration_api(listener, api, shutdown)),
        };
        Self {
            endpoint: ServedEndpoint::LoopbackTcp(address),
            http_client: reqwest::Client::new(),
            shutdown: config.shutdown.clone(),
            tool_calls,
            task,
            publication: None,
            readiness_proof,
        }
    }

    pub(crate) fn unix(config: &CollaborationApiConfig, socket: &Path) -> Self {
        let listener = UnixListener::bind(socket).expect("bind Unix socket");
        let api = collaboration_api_router(config, CollaborationApiListener::UnixSocket);
        let tool_calls = api.tool_calls();
        let task = tokio::spawn(serve_collaboration_api(
            listener,
            api,
            config.shutdown.clone(),
        ));
        Self {
            endpoint: ServedEndpoint::UnixSocket(socket.to_owned()),
            http_client: reqwest::Client::new(),
            shutdown: config.shutdown.clone(),
            tool_calls,
            task,
            publication: None,
            readiness_proof: None,
        }
    }

    /// The URL a client names for `endpoint`; a Unix-socket client names localhost.
    pub(crate) fn url(&self, endpoint: McpEndpoint) -> String {
        let path = endpoint.path();
        match &self.endpoint {
            ServedEndpoint::LoopbackTcp(address) => format!("http://{address}{path}"),
            ServedEndpoint::UnixSocket(_) => format!("http://localhost{path}"),
        }
    }

    /// An rmcp client of `endpoint` over this listener's transport.
    pub(crate) async fn client(&self, endpoint: McpEndpoint) -> RunningService<RoleClient, ()> {
        self.client_with(endpoint, ()).await
    }

    /// An rmcp client of `endpoint` over this listener's transport whose `handler` receives
    /// what the server sends it, such as notifications.
    pub(crate) async fn client_with<THandler: ClientHandler>(
        &self,
        endpoint: McpEndpoint,
        handler: THandler,
    ) -> RunningService<RoleClient, THandler> {
        let url = self.url(endpoint);
        match &self.endpoint {
            ServedEndpoint::LoopbackTcp(_) => handler
                .serve(StreamableHttpClientTransport::from_uri(url))
                .await
                .expect("rmcp client over TCP"),
            ServedEndpoint::UnixSocket(socket) => handler
                .serve(StreamableHttpClientTransport::with_client(
                    UnixSocketHttpClient::new(&socket.to_string_lossy(), &url),
                    StreamableHttpClientTransportConfig::with_uri(url),
                ))
                .await
                .expect("rmcp client over the Unix socket"),
        }
    }

    /// Calls one tool through a fresh rmcp client of the endpoint that serves it.
    pub(crate) async fn call_tool(&self, name: &str, arguments: Value) -> CallToolResult {
        self.call_tool_on(tool_endpoint(name), name, arguments)
            .await
    }

    /// Calls one tool on `endpoint`, whether or not that endpoint serves it.
    pub(crate) async fn call_tool_on(
        &self,
        endpoint: McpEndpoint,
        name: &str,
        arguments: Value,
    ) -> CallToolResult {
        let client = self.client(endpoint).await;
        let arguments = arguments
            .as_object()
            .expect("tool arguments are an object")
            .clone();
        let result = client
            .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(arguments))
            .await
            .unwrap_or_else(|error| panic!("{name} call: {error}"));
        client.cancel().await.expect("close rmcp client");
        result
    }

    /// Posts one `tools/call` message to the endpoint that serves its tool.
    pub(crate) async fn post(&self, message: &Value) -> (reqwest::StatusCode, Value) {
        let tool = message
            .pointer("/params/name")
            .and_then(Value::as_str)
            .filter(|_| message["method"] == "tools/call")
            .expect("post routes tool calls only; name another message's endpoint with post_to");
        self.post_to(tool_endpoint(tool), message).await
    }

    /// Posts one JSON-RPC message to `endpoint` over TCP without a client handshake; stateless
    /// calls need none. Answers the JSON-RPC response, whether sent as JSON or as one SSE event.
    pub(crate) async fn post_to(
        &self,
        endpoint: McpEndpoint,
        message: &Value,
    ) -> (reqwest::StatusCode, Value) {
        let response = self
            .http_client
            .post(self.url(endpoint))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
            .json(message)
            .send()
            .await
            .expect("POST to the collaboration API");
        let status = response.status();
        let body = response.text().await.expect("response body");
        let encoded = body
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .find(|data| !data.is_empty())
            .unwrap_or(body.as_str());
        (
            status,
            serde_json::from_str(encoded).unwrap_or(Value::String(body.clone())),
        )
    }

    /// Sends a tool call and then drops the connection before its answer, as a client that
    /// goes away does.
    pub(crate) async fn abandon_tool_call(&self, name: &str, arguments: Value) {
        let path = tool_endpoint(name).path();
        let body = serde_json::to_vec(&serde_json::json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))
        .expect("tool call JSON");
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: {TEST_PROTOCOL_VERSION}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        match &self.endpoint {
            ServedEndpoint::LoopbackTcp(address) => {
                let mut stream = tokio::net::TcpStream::connect(address)
                    .await
                    .expect("connect TCP");
                send_and_abandon(&mut stream, head.as_bytes(), &body, &self.tool_calls).await;
            }
            ServedEndpoint::UnixSocket(socket) => {
                let mut stream = tokio::net::UnixStream::connect(socket)
                    .await
                    .expect("connect Unix socket");
                send_and_abandon(&mut stream, head.as_bytes(), &body, &self.tool_calls).await;
            }
        }
    }

    pub(crate) fn active_calls(&self) -> usize {
        self.tool_calls.running()
    }

    pub(crate) async fn join_active_calls(&self) {
        self.tool_calls.ended().await;
    }

    /// Waits until the number of handlers in flight is `expected`, or fails at `deadline`.
    pub(crate) async fn await_active_calls(&self, expected: usize, deadline: Duration) {
        tokio::time::timeout(deadline, async {
            while self.active_calls() != expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {expected} calls in flight, found {}",
                self.active_calls()
            )
        });
    }

    pub(crate) async fn stop(self) {
        self.stop_reporting()
            .await
            .expect("API stops and its calls settle");
    }

    /// Cancels the API and answers what the listener reported when it stopped.
    pub(crate) async fn stop_reporting(self) -> io::Result<()> {
        self.shutdown.cancel();
        let stopped = self.task.await.expect("API task join");
        drop(self.publication);
        stopped
    }
}

async fn send_and_abandon<TStream>(
    stream: &mut TStream,
    head: &[u8],
    body: &[u8],
    tool_calls: &ToolCallRegistry,
) where
    TStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    stream.write_all(head).await.expect("write request head");
    stream.write_all(body).await.expect("write request body");
    stream.flush().await.expect("flush request");
    tokio::time::timeout(Duration::from_secs(5), async {
        while tool_calls.running() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the abandoned call starts");
    let mut early = [0_u8; 1];
    let answered = tokio::time::timeout(Duration::from_millis(200), stream.read(&mut early)).await;
    assert!(
        answered.is_err(),
        "the call answered before it was abandoned"
    );
}

/// The endpoint that serves `tool`, from the routers the endpoints are built from.
pub(crate) fn tool_endpoint(tool: &str) -> McpEndpoint {
    crate::mcp_server::endpoint_serving(tool)
        .unwrap_or_else(|| panic!("no endpoint serves {tool}; name one with call_tool_on"))
}
