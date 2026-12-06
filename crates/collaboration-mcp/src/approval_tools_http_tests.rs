//! `approvals/DEL-15` stage 1 on the real listeners: the four approval tools answer only a
//! verified Hop 1 session caller, on loopback TCP and on the owner Unix socket alike. A
//! bearerless call is refused `authenticationRequired`, an invalid or revoked bearer gets HTTP
//! 401, and a bearer for another session is a caller mismatch; none of them reaches caller
//! admission or the approval unit (so no proof lookup and no Central call). A verified caller
//! reaches the unit as its own session, and Central's reply or a lost write's operation id
//! returns whole.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, UuidIdentity};
use collaboration_service::SessionMcpTokenRegistry;
use collaboration_service::collaboration_application::{
    approval_operations::ApprovalOperations, message_operations::MessageCallerAdmission,
};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, ClientJsonRpcMessage, ClientRequest,
        NumberOrString, ServerJsonRpcMessage, ServerResult,
    },
    transport::{
        UnixSocketHttpClient,
        streamable_http_client::{
            StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse,
        },
    },
};
use serde_json::{Value, json};
use switchboard_coordination_ports::approval_tools::{
    AdmittedLocalSession, ApprovalCoordinationPort, ApprovalDecideCall, ApprovalLostAnswer,
    ApprovalOperationFuture, ApprovalPassOnCall, ApprovalRequestId, ApprovalToolRefusal,
    DecideApprovalAsSessionReply, ListApprovalsForSessionReply, PassOnApprovalReply,
    ReadApprovalForSessionReply, SessionId, SessionRef,
};
use switchboard_coordination_ports::message_tools::MessageOperationFuture;

use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};

const MACHINE: &str = "019f0000-0000-7000-8000-000000000007";
const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const MINTED_PREFIX: &str = "01";
const PARENT: &str = "parent-session";

/// Counts every call that got past the Hop 1 gate: local admission, then the approval unit,
/// whose first act is the proof lookup.
#[derive(Default)]
struct ApprovalUnit {
    admitted: Mutex<Vec<Option<SessionId>>>,
    unit_calls: AtomicUsize,
}

impl MessageCallerAdmission for ApprovalUnit {
    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        self.admitted.lock().unwrap().push(reported.clone());
        let session_id = reported.unwrap();
        Box::pin(std::future::ready(Ok(
            AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
                machine_id: MACHINE.parse().unwrap(),
                session_id,
            }),
        )))
    }
}

impl ApprovalCoordinationPort for ApprovalUnit {
    fn list<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: Option<ApprovalRequestId>,
    ) -> ApprovalOperationFuture<'call, ListApprovalsForSessionReply> {
        self.unit_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(ListApprovalsForSessionReply::Page {
            items: Vec::new(),
            next: None,
        })))
    }

    fn read<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: ApprovalRequestId,
    ) -> ApprovalOperationFuture<'call, ReadApprovalForSessionReply> {
        self.unit_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(
            ReadApprovalForSessionReply::NotVisible {},
        )))
    }

    fn decide<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        call: ApprovalDecideCall,
    ) -> ApprovalOperationFuture<'call, DecideApprovalAsSessionReply> {
        self.unit_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Err(ApprovalToolRefusal::AnswerLost(
            ApprovalLostAnswer::Write {
                operation_id: call.operation_id,
            },
        ))))
    }

    fn pass_on<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: ApprovalPassOnCall,
    ) -> ApprovalOperationFuture<'call, PassOnApprovalReply> {
        self.unit_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Ok(PassOnApprovalReply::TooLate {})))
    }
}

fn session(id: &str) -> collaboration_protocol::SessionRef {
    collaboration_protocol::SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(TEST_SERVICE_ID.to_owned()).unwrap(),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
        },
        session_id: collaboration_protocol::SessionId::try_from(id.to_owned()).unwrap(),
    }
}

fn configured(
    directory: &std::path::Path,
) -> (
    crate::CollaborationApiConfig,
    Arc<ApprovalUnit>,
    Arc<SessionMcpTokenRegistry>,
) {
    let unit = Arc::new(ApprovalUnit::default());
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-12-05T10:00:00Z".parse().unwrap(),
    ));
    let application = test_identity()
        .build()
        .with_approvals(ApprovalOperations::new(unit.clone(), unit.clone(), clock));
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let mut config = api_config(application, directory);
    config.mcp_token_authenticator = Some(Arc::clone(&registry) as _);
    (config, unit, registry)
}

fn tool_call(name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    })
}

/// What a call came back with: an HTTP 401 before dispatch, or a tool result.
#[derive(Debug)]
enum Answer {
    Unauthorized,
    Tool { is_error: bool, structured: Value },
}

async fn post_tcp(url: &str, bearer: Option<&str>, name: &str, arguments: Value) -> Answer {
    let mut request = reqwest::Client::new()
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
        .json(&tool_call(name, arguments));
    if let Some(token) = bearer {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = request.send().await.unwrap();
    if response.status() == StatusCode::UNAUTHORIZED {
        return Answer::Unauthorized;
    }
    let text = response.text().await.unwrap();
    let encoded = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .find(|data| !data.is_empty())
        .unwrap_or(text.as_str());
    let body: Value = serde_json::from_str(encoded).unwrap();
    Answer::Tool {
        is_error: body["result"]["isError"] == json!(true),
        structured: body["result"]["structuredContent"].clone(),
    }
}

async fn post_unix(
    socket: &std::path::Path,
    bearer: Option<&str>,
    name: &str,
    arguments: Value,
) -> Answer {
    let client = UnixSocketHttpClient::new(&socket.to_string_lossy(), "http://localhost");
    let Value::Object(arguments) = arguments else {
        panic!("tool arguments are an object");
    };
    let id = NumberOrString::Number(1);
    let message = ClientJsonRpcMessage::request(
        ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new(name.to_owned()).with_arguments(arguments),
        )),
        id,
    );
    let mut headers = std::collections::HashMap::new();
    headers.insert(
        http::HeaderName::from_static("mcp-protocol-version"),
        http::HeaderValue::from_static(TEST_PROTOCOL_VERSION),
    );
    if let Some(token) = bearer {
        headers.insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
    }
    let response = client
        .post_message(
            Arc::from(format!(
                "http://localhost{}",
                McpEndpoint::Coordination.path()
            )),
            message,
            None,
            None,
            headers,
        )
        .await;
    let message = match response {
        Err(StreamableHttpError::AuthRequired(_)) => return Answer::Unauthorized,
        Err(error) => panic!("Unix call failed: {error}"),
        Ok(StreamableHttpPostResponse::Json(message, _)) => message,
        Ok(StreamableHttpPostResponse::Sse(mut events, _)) => {
            use futures_util::StreamExt as _;
            loop {
                let event = events.next().await.unwrap().unwrap();
                if let Some(data) = event.data.filter(|data| !data.is_empty()) {
                    break serde_json::from_str(&data).unwrap();
                }
            }
        }
        Ok(_) => panic!("no answer"),
    };
    let ServerJsonRpcMessage::Response(response) = message else {
        panic!("expected a response");
    };
    let ServerResult::CallToolResult(result) = response.result else {
        panic!("expected a tool result");
    };
    Answer::Tool {
        is_error: result.is_error == Some(true),
        structured: result.structured_content.unwrap(),
    }
}

fn assert_refused_before_dispatch(answer: &Answer, kind: &str, unit: &ApprovalUnit) {
    match answer {
        Answer::Tool {
            is_error: true,
            structured,
        } => assert_eq!(structured["kind"], json!(kind), "{structured}"),
        other => panic!("expected {kind}: {other:?}"),
    }
    assert!(unit.admitted.lock().unwrap().is_empty(), "admission ran");
    assert_eq!(
        unit.unit_calls.load(Ordering::SeqCst),
        0,
        "proof lookup ran"
    );
}

#[tokio::test]
async fn loopback_tcp_refuses_every_unverified_caller_before_proof_lookup() {
    // Arrange
    let directory = tempfile::tempdir().unwrap();
    let (config, unit, registry) = configured(directory.path());
    let parent = registry.mint_bound(session(PARENT), None).unwrap();
    let parent_token = parent.bearer_token().to_owned();
    let api = ServedApi::tcp(&config).await;
    let url = api.url(McpEndpoint::Coordination);
    let list = || json!({});

    // Act / Assert: bearerless, whether or not it names a session.
    for arguments in [list(), json!({"callerSessionId": PARENT})] {
        for tool in [
            "approval_list",
            "approval_read",
            "approval_decide",
            "approval_pass_on",
        ] {
            let answer = post_tcp(&url, None, tool, arguments.clone()).await;
            assert_refused_before_dispatch(&answer, "authenticationRequired", &unit);
        }
    }
    // An invalid bearer never reaches dispatch.
    let answer = post_tcp(&url, Some("sb_mcp_invalid"), "approval_list", list()).await;
    assert!(matches!(answer, Answer::Unauthorized), "{answer:?}");
    // A bearer for another session is a caller mismatch.
    let answer = post_tcp(
        &url,
        Some(&parent_token),
        "approval_list",
        json!({"callerSessionId": "another-session"}),
    )
    .await;
    assert_refused_before_dispatch(&answer, "callerMismatch", &unit);
    // A revoked (pre-restore) bearer gets 401.
    registry.revoke_session(&session(PARENT));
    let answer = post_tcp(&url, Some(&parent_token), "approval_list", list()).await;
    assert!(matches!(answer, Answer::Unauthorized), "{answer:?}");
    assert_eq!(unit.unit_calls.load(Ordering::SeqCst), 0);

    api.stop().await;
}

#[tokio::test]
async fn a_verified_caller_reaches_the_unit_as_its_own_session_and_gets_the_reply_whole() {
    // Arrange
    let directory = tempfile::tempdir().unwrap();
    let (config, unit, registry) = configured(directory.path());
    let parent = registry.mint_bound(session(PARENT), None).unwrap();
    let token = parent.bearer_token().to_owned();
    let api = ServedApi::tcp(&config).await;
    let url = api.url(McpEndpoint::Coordination);

    // Act
    let page = post_tcp(&url, Some(&token), "approval_list", json!({})).await;
    let lost = post_tcp(
        &url,
        Some(&token),
        "approval_decide",
        json!({"requestId": REQUEST, "answer": {"kind": "approval", "optionId": 1}}),
    )
    .await;

    // Assert
    let Answer::Tool {
        is_error: false,
        structured,
    } = page
    else {
        panic!("expected a page: {page:?}");
    };
    assert_eq!(
        structured,
        json!({"kind": "returned", "value": {"kind": "page", "items": [], "next": null}})
    );
    let Answer::Tool {
        is_error: true,
        structured,
    } = lost
    else {
        panic!("expected a lost write: {lost:?}");
    };
    let operation_id = structured["value"]["reason"]["operationId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(structured["value"]["reason"]["kind"], json!("write"));
    assert!(operation_id.starts_with(MINTED_PREFIX), "{operation_id}");
    assert_eq!(
        uuid::Uuid::parse_str(&operation_id)
            .unwrap()
            .get_version_num(),
        7
    );
    let admitted = unit.admitted.lock().unwrap().clone();
    assert_eq!(admitted.len(), 2);
    assert!(
        admitted
            .iter()
            .all(|reported| reported.as_ref().map(SessionId::as_str) == Some(PARENT))
    );
    assert!(!structured.to_string().contains(&token), "bearer echoed");

    api.stop().await;
}

#[tokio::test]
async fn the_owner_socket_gates_approval_tools_on_a_verified_session_too() {
    // Arrange
    // A short per-user temp root and socket name keep the path within SUN_LEN.
    let directory = tempfile::Builder::new().prefix("cr").tempdir().unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let socket = directory.path().join("c.sock");
    let (config, unit, registry) = configured(directory.path());
    let parent = registry.mint_bound(session(PARENT), None).unwrap();
    let token = parent.bearer_token().to_owned();
    let api = ServedApi::unix(&config, &socket);

    // Act / Assert: the owner socket grants nothing to a bearerless approval call.
    let answer = post_unix(&socket, None, "approval_list", json!({})).await;
    assert_refused_before_dispatch(&answer, "authenticationRequired", &unit);
    let answer = post_unix(&socket, Some("sb_mcp_invalid"), "approval_list", json!({})).await;
    assert!(matches!(answer, Answer::Unauthorized), "{answer:?}");
    assert_eq!(unit.unit_calls.load(Ordering::SeqCst), 0);
    let answer = post_unix(&socket, Some(&token), "approval_list", json!({})).await;
    assert!(
        matches!(&answer, Answer::Tool { is_error: false, structured } if structured["value"]["next"] == Value::Null),
        "{answer:?}"
    );
    assert_eq!(unit.unit_calls.load(Ordering::SeqCst), 1);

    api.stop().await;
}
