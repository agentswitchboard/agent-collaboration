//! The Host's listeners over real HTTP: the local one believes an admitted chat that names
//! itself; the one Tailscale Serve forwards to believes nobody without a credential, whatever
//! host name a caller writes; and neither answers for the other's name.

use super::{BoundCollaborationApi, ServedCollaborationApi};
use collaboration_mcp::{CollaborationApiConfig, ProxyAuthority};
use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, SessionId, SessionRef};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::{io, net::SocketAddr, num::NonZeroU16, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

const SERVICE: &str = "00000000-0000-4000-8000-000000000001";
const EPOCH: &str = "00000000-0000-4000-8000-000000000002";
const PROXY_HOST: &str = "node.example.ts.net:8443";

fn admitted_chat() -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: SERVICE.to_owned().try_into().expect("service"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
        },
        session_id: SessionId::try_from("admitted-chat".to_owned()).expect("session"),
    }
}

/// A Host's listeners with remote access on, and one admitted chat.
struct Listeners {
    served: ServedCollaborationApi,
    local: SocketAddr,
    proxied: SocketAddr,
    shutdown: CancellationToken,
    /// The credential of a session that the Router started.
    #[cfg(target_os = "macos")]
    session_credential: String,
    _directory: tempfile::TempDir,
}

impl Listeners {
    async fn start() -> Self {
        switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
        let proxy = ProxyAuthority::new(
            "node.example.ts.net".to_owned(),
            NonZeroU16::new(8443).expect("port"),
        )
        .expect("proxy authority");
        let bound = BoundCollaborationApi::bind(([127, 0, 0, 1], 0).into(), Some(proxy))
            .await
            .expect("both listeners");
        let proxied = bound.proxied_address().expect("proxied listener");
        let advertised = bound.mcp_selectors();
        let tokens = Arc::new(SessionMcpTokenRegistry::new());
        // Both marks, in the order admission sets them.
        tokens.require_bearer_token(&admitted_chat());
        tokens.admit_interactive_chat(&admitted_chat());
        #[cfg(target_os = "macos")]
        let session_credential = {
            let mut session = admitted_chat();
            session.session_id = SessionId::try_from("router-session".to_owned()).expect("session");
            let bearer = tokens.mint_bound(session, None).expect("a session token");
            format!("Bearer {}", bearer.bearer_token())
        };
        let directory = tempfile::tempdir().expect("service directory");
        // It stands still, so that no look is ever late.
        let start = "2030-01-01T00:00:00Z".parse().expect("time");
        let clock = Arc::new(router_clock::ManualClock::new(start));
        let shutdown = CancellationToken::new();
        let served = bound.serve(
            None,
            &mut tokio::task::JoinSet::new(),
            &CollaborationApiConfig {
                application: ApplicationFixture::new(SERVICE, EPOCH)
                    .expect("identity")
                    .build(),
                service_directory: directory.path().to_owned(),
                native_definitions: None,
                router_executable_check: Arc::new(
                    collaboration_mcp::FixedRouterExecutableRelation(
                        collaboration_protocol::RouterExecutableRelation::Match,
                    ),
                ),
                mcp_token_authenticator: Some(tokens),
                session_read: None,
                concurrent_requests: collaboration_mcp::DEFAULT_CONCURRENT_REQUESTS,
                shutdown: shutdown.clone(),
            },
            crate::local_caller_descent::local_callers(clock),
        );
        let local = served.local_address();
        for selector in [
            advertised.session,
            advertised.coordination,
            advertised.workspace,
        ] {
            assert!(
                selector.url.starts_with(&format!("http://{local}/")),
                "the manifest names the local listener: {}",
                selector.url
            );
        }
        assert_ne!(local, proxied);
        Self {
            served,
            local,
            proxied,
            shutdown,
            #[cfg(target_os = "macos")]
            session_credential,
            _directory: directory,
        }
    }

    async fn stop(mut self) {
        self.shutdown.cancel();
        self.served.stopped().await.expect("listeners stop");
    }
}

/// One call of a tool of each family that names the admitted chat.
fn calls() -> [(McpEndpoint, &'static str, Value); 4] {
    let chat = admitted_chat();
    let caller = json!({"callerSessionId": chat.session_id});
    [
        (McpEndpoint::Coordination, "approval_list", caller.clone()),
        (McpEndpoint::Coordination, "wake_list", caller),
        (
            McpEndpoint::Workspace,
            "workspace_list",
            json!({"callerSessionId": chat.session_id, "includeArchived": false,
                "cursor": {"order": "oldestFirst", "position": null}, "limit": 20}),
        ),
        (
            McpEndpoint::Session,
            "conversation_create",
            json!({
                "operationId": "019a0000-0000-7000-8000-000000004401",
                "endpoint": chat.endpoint,
                "workingDirectory": "/",
                "access": "workspace-write",
                "mode": "plan",
                "createdBy": chat,
            }),
        ),
    ]
}

async fn call(
    address: SocketAddr,
    host: Option<&str>,
    (endpoint, tool, arguments): (McpEndpoint, &str, Value),
) -> (StatusCode, Value) {
    let mut request = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client")
        .post(format!("http://{address}{}", endpoint.path()))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}}));
    if let Some(host) = host {
        request = request.header("Host", host);
    }
    let response = request.send().await.expect("HTTP answer");
    let status = response.status();
    let body = response.text().await.expect("body");
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

#[tokio::test]
async fn only_the_local_listener_believes_an_admitted_chat_that_names_itself() {
    let listeners = Listeners::start().await;

    for local_call in calls() {
        let tool = local_call.1;
        let (status, answer) = call(listeners.local, None, local_call).await;
        assert_eq!(status, StatusCode::OK, "{tool}: {answer}");
        assert!(
            answer.get("result").is_some()
                && !answer.to_string().contains("authenticationRequired"),
            "{tool} on the local listener: {answer}"
        );
    }

    let forged_port = format!("127.0.0.1:{}", listeners.local.port());
    for host in [PROXY_HOST, "localhost", "127.0.0.1", forged_port.as_str()] {
        for forwarded in calls() {
            let tool = forwarded.1;
            let (status, answer) = call(listeners.proxied, Some(host), forwarded).await;
            assert_eq!(status, StatusCode::OK, "{tool} as {host}: {answer}");
            assert_eq!(
                answer.pointer("/result/structuredContent/kind"),
                Some(&json!("authenticationRequired")),
                "{tool} through the proxy as {host}: {answer}"
            );
        }
    }
    listeners.stop().await;
}

#[tokio::test]
async fn the_local_listener_does_not_answer_to_the_proxys_host_name() {
    let listeners = Listeners::start().await;

    for forwarded in calls() {
        let tool = forwarded.1;
        let (status, answer) = call(listeners.local, Some(PROXY_HOST), forwarded).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{tool}: {answer}");
    }
    listeners.stop().await;
}

#[cfg(target_os = "macos")]
#[path = "collaboration_api_serving_programs_test.rs"]
mod started_programs;

#[tokio::test]
async fn without_remote_access_there_is_no_second_listener() {
    let bound = BoundCollaborationApi::bind(([127, 0, 0, 1], 0).into(), None)
        .await
        .expect("local listener");

    assert_eq!(bound.proxied_address(), None);
}

#[tokio::test]
async fn reported_listener_failure_stops_without_repolling_the_failed_task() {
    // Arrange: one listener fails at once; the other serves until shutdown.
    let shutdown = CancellationToken::new();
    let serving = shutdown.clone();
    let mut served = ServedCollaborationApi {
        local_address: ([127, 0, 0, 1], 0).into(),
        tasks: vec![
            tokio::spawn(async { Err(io::Error::other("listener failed")) }),
            tokio::spawn(async move {
                serving.cancelled().await;
                Ok(())
            }),
        ],
        _socket_cleanup: None,
    };

    // Act
    let failure = tokio::time::timeout(Duration::from_secs(1), served.failure())
        .await
        .expect("the failed listener is reported");
    shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(1), served.stopped())
        .await
        .expect("stopping does not wait on the failed task again");

    // Assert
    assert_eq!(failure.to_string(), "listener failed");
    assert!(stopped.is_ok(), "{stopped:?}");
    assert!(served.tasks.is_empty());
}
