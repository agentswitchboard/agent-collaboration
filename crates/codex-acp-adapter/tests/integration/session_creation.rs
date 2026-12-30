use crate::conversation_operation_recorder;
use crate::native_permission_echo;
use codex_acp_adapter::{
    AcpSchemaCatalog, AcpSessionBinding, McpConfiguration, SessionSetupError, SessionSetupInputs,
};
use codex_native_integration::{
    NativePayloadSchemas, NativeProtocolConnection, NativeSchemaBundle,
};
use conversation_operation_recorder::AcceptingConversationRecorder;
use futures_util::{SinkExt, StreamExt};
use native_permission_echo::applied_router_sandbox;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

#[cfg(target_os = "macos")]
#[path = "../session_creation/private_scratch_alias.rs"]
mod private_scratch_alias;

const TEST_SCRATCH: &str =
    "/tmp/router-acp-tests/scratch/session-00000000-0000-4000-8000-000000000099";
fn ensure_test_scratch() {
    use std::os::unix::fs::PermissionsExt;
    assert!(std::fs::create_dir_all(TEST_SCRATCH).is_ok());
    assert!(std::fs::set_permissions(TEST_SCRATCH, std::fs::Permissions::from_mode(0o700)).is_ok());
}

#[tokio::test]
async fn new_session_mints_scoped_configuration_receipt_and_checks_effective_cwd() {
    ensure_test_scratch();
    for (creating, effective_cwd, effective_reviewer) in [
        (true, "/work/project", "auto_review"),
        (true, "/wrong/project", "auto_review"),
        (false, "/work/project", "user"),
        (false, "/wrong/project", "user"),
    ] {
        let mut catalog =
            AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("catalog: {error}"));
        let mut definitions = serde_json::Map::new();
        for name in [
            "ThreadRead",
            "ThreadFork",
            "ThreadResume",
            "ThreadStart",
            "ThreadLoadedList",
            "TurnStart",
            "TurnSteer",
            "TurnInterrupt",
        ] {
            definitions.insert(format!("{name}Params"), json!({"type":"object"}));
            definitions.insert(format!("{name}Response"), json!({"type":"object"}));
        }
        let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))
                .unwrap_or_else(|error| panic!("JSON: {error}")),
        )]))
        .unwrap_or_else(|error| panic!("bundle: {error}"));
        let schemas = Arc::new(
            NativePayloadSchemas::from_bundle(&bundle)
                .unwrap_or_else(|error| panic!("schemas: {error}")),
        );
        let generation: collaboration_protocol::CodexGeneration = serde_json::from_value(
            json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
        )
        .unwrap_or_else(|error| panic!("generation: {error}"));
        let server_config =
            json!({"name":"notes","command":"/usr/bin/example","args":["--stdio"],"env":[]});
        let configuration =
            McpConfiguration::parse(&mut catalog, std::slice::from_ref(&server_config))
                .unwrap_or_else(|error| panic!("MCP: {error}"));
        let (client, server) =
            tokio::net::UnixStream::pair().unwrap_or_else(|error| panic!("pair: {error}"));
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let fixture = tokio::spawn(async move {
            let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let frame = server
                .next()
                .await
                .unwrap_or_else(|| panic!("request"))
                .unwrap_or_else(|error| panic!("frame: {error}"));
            let request: Value = serde_json::from_str(
                frame
                    .to_text()
                    .unwrap_or_else(|error| panic!("text: {error}")),
            )
            .unwrap_or_else(|error| panic!("request JSON: {error}"));
            if creating {
                assert_eq!(request["method"], "thread/start");
                assert_eq!(request["params"]["cwd"], "/work/project");
                assert_eq!(request["params"]["model"], "gpt-5.6-sol");
                assert_eq!(
                    request["params"]["config"]["model_reasoning_effort"],
                    "medium"
                );
                assert_eq!(request["params"]["allowProviderModelFallback"], false);
                assert_eq!(request["params"]["threadSource"], "user");
                assert_eq!(request["params"]["permissions"], "router-write-restricted");
                assert_eq!(
                    request["params"]["config"]["permissions.router-write-restricted.extends"],
                    ":read-only"
                );
                let canonical_scratch = std::fs::canonicalize(TEST_SCRATCH)
                    .unwrap_or_else(|error| panic!("canonical scratch: {error}"))
                    .to_string_lossy()
                    .into_owned();
                assert_eq!(
                    request["params"]["config"]["permissions.router-write-restricted.filesystem"]
                        [&canonical_scratch],
                    "write"
                );
                assert!(
                    request["params"]["config"]
                        .get("permissions.router-write-restricted")
                        .is_none()
                );
                assert!(request["params"].get("sandbox").is_none());
                assert!(request["params"].get("approvalPolicy").is_none());
                assert_eq!(request["params"]["approvalsReviewer"], "auto_review");
                assert_eq!(
                    request["params"]["config"]["mcp_servers"]["notes"]["args"],
                    json!(["--stdio"])
                );
            } else {
                assert_eq!(request["method"], "thread/resume");
                assert_eq!(request["params"], json!({"threadId":"new-thread"}));
            }
            let mut sandbox = applied_router_sandbox(&request);
            if creating {
                sandbox["writableRoots"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("/desktop/visualizations/thread"));
            }
            server.send(Message::Text(json!({"id":request["id"],"result":{"cwd":effective_cwd,"model":"gpt-5.6-sol","approvalPolicy":"on-request","approvalsReviewer":effective_reviewer,"activePermissionProfile":{"id":"router-write-restricted","extends":":read-only"},"sandbox":sandbox,"thread":{"id":"new-thread","cwd":effective_cwd,"status":{"type":"idle"},"turns":[{"id":"old-turn","items":[{"type":"agentMessage","id":"message","text":"previous answer"}]}]}}}).to_string().into())).await.unwrap_or_else(|error| panic!("send: {error}"));
        });
        let result = if creating {
            AcpSessionBinding::create(
                    &mut catalog,
                    SessionSetupInputs {
actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: std::sync::Arc::new(crate::recording_scratch_scopes::RecordingScratchScopes::default()),
            operation_id: None,
                        recorder: Arc::new(AcceptingConversationRecorder),
                        connection,
                        schemas,
                        generation: generation.clone(),
                        params: json!({"cwd":"/work/project","mcpServers":[server_config],"_meta":{"codexRouter":{"model":"gpt-5.6-sol","effort":"medium","access":"write-restricted","scratchScope":"session-00000000-0000-4000-8000-000000000099","scratchPath":TEST_SCRATCH,"createdBy":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"},"approver":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"}}}}),
                    },
                )
                .await
        } else {
            AcpSessionBinding::load_existing(
                &mut catalog,
                SessionSetupInputs {
                    actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
                    scratch_scopes: std::sync::Arc::new(
                        crate::recording_scratch_scopes::RecordingScratchScopes::default(),
                    ),
                    operation_id: None,
                    recorder: Arc::new(AcceptingConversationRecorder),
                    connection,
                    schemas,
                    generation: generation.clone(),
                    params: json!({"sessionId":"new-thread","cwd":"/work/project","mcpServers":[]}),
                },
            )
            .await
            .map(|(session, history)| {
                assert_eq!(history.len(), 1);
                assert_eq!(
                    history[0]["params"]["update"]["content"]["text"],
                    "previous answer"
                );
                session
            })
        };
        fixture
            .await
            .unwrap_or_else(|error| panic!("fixture: {error}"));
        if effective_cwd == "/work/project" {
            let mut session = result.unwrap_or_else(|error| panic!("create: {error}"));
            assert_eq!(
                session.new_session_result()["sessionId"],
                json!("new-thread")
            );
            if creating {
                assert_eq!(
                    session.new_session_result()["_meta"]["codexRouter"]["permissionDifferences"],
                    json!(["writableRoots"])
                );
                // R3: write-restricted is an explicit narrower access, not auto.
                assert_eq!(
                    session.new_session_result()["_meta"]["codexRouter"]["permissionMode"],
                    json!({"access":"write-restricted","actual":"write-restricted","reason":"autoNotRealized"})
                );
            }
            assert_eq!(
                session.accepts_configuration(&generation, "new-thread", &configuration),
                creating
            );
            assert!(!session.accepts_configuration(&generation, "other-thread", &configuration));
            let mut replaced = generation.clone();
            replaced.generation = 2_u64
                .try_into()
                .unwrap_or_else(|error| panic!("replacement: {error}"));
            assert!(!session.accepts_configuration(&replaced, "new-thread", &configuration));
            let mismatched = session
                .resume_with_receipt(
                    &mut catalog,
                    &replaced,
                    &json!({"sessionId":"new-thread","cwd":"/work/project","mcpServers":[]}),
                    None,
                )
                .await;
            assert!(matches!(
                mismatched,
                Err(SessionSetupError::ConfigurationMismatch)
            ));
            let changed_settings = session.resume_with_receipt(&mut catalog, &generation, &json!({"sessionId":"new-thread","cwd":"/work/project","mcpServers":[{"name":"other","command":"/usr/bin/example","args":[],"env":[]}]}), None).await;
            assert!(matches!(
                changed_settings,
                Err(SessionSetupError::ConfigurationMismatch)
            ));
        } else {
            assert!(matches!(
                result,
                Err(SessionSetupError::ConfigurationMismatch)
            ));
        }
    }
}

#[tokio::test]
async fn aggregate_cold_load_skips_history_larger_than_adapter_replay_capacity() {
    let mut catalog = AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("catalog: {error}"));
    let definitions: serde_json::Map<String, Value> = [
        "ThreadFork",
        "ThreadLoadedList",
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "TurnInterrupt",
        "TurnStart",
        "TurnSteer",
    ]
    .into_iter()
    .flat_map(|name| {
        [
            (format!("{name}Params"), json!({"type":"object"})),
            (format!("{name}Response"), json!({"type":"object"})),
        ]
    })
    .collect();
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))
            .unwrap_or_else(|error| panic!("JSON: {error}")),
    )]))
    .unwrap_or_else(|error| panic!("bundle: {error}"));
    let schemas = Arc::new(
        NativePayloadSchemas::from_bundle(&bundle)
            .unwrap_or_else(|error| panic!("schemas: {error}")),
    );
    let generation = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )
    .unwrap_or_else(|error| panic!("generation: {error}"));
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let connection = NativeProtocolConnection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    let items = (0..1025)
        .map(|index| json!({"type":"agentMessage","id":format!("message-{index}"),"text":"old reply"}))
        .collect::<Vec<_>>();
    let fixture = tokio::spawn(async move {
        let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let frame = server.next().await.unwrap().unwrap();
        let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(request["method"], "thread/resume");
        assert_eq!(request["params"], json!({"threadId":"long-thread"}));
        server.send(Message::Text(json!({
            "id":request["id"],
            "result":{"cwd":"/work","thread":{"id":"long-thread","cwd":"/work","status":{"type":"idle"},"turns":[{"id":"turn-1","status":"completed","items":items}]}}
        }).to_string().into())).await.unwrap();
    });

    let scratch_scopes =
        Arc::new(crate::recording_scratch_scopes::RecordingScratchScopes::default());
    let result = AcpSessionBinding::load_existing(
        &mut catalog,
        SessionSetupInputs {
            actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: Arc::clone(&scratch_scopes)
                as Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            connection,
            schemas,
            generation,
            params: json!({
                "sessionId":"long-thread",
                "cwd":"/work",
                "mcpServers":[],
                "_meta":{"codex-router/replayHistory":false}
            }),
        },
    )
    .await;

    let (session, history) = result.unwrap_or_else(|error| panic!("cold aggregate load: {error}"));
    assert_eq!(session.session_id(), "long-thread");
    assert!(history.is_empty());
    assert!(
        scratch_scopes.events().is_empty(),
        "cold reopen acquires no scratch lease"
    );
    drop(session);
    assert!(
        scratch_scopes.events().is_empty(),
        "cold reopen releases no scratch lease"
    );
    fixture.await.unwrap();
}

#[tokio::test]
async fn fork_session_sends_exact_model_choice_to_native_runtime() {
    ensure_test_scratch();
    // The second case omits both choices: the source thread's own values govern.
    for explicit_choice in [true, false] {
        let mut catalog =
            AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("catalog: {error}"));
        let mut definitions = serde_json::Map::new();
        for name in [
            "ThreadFork",
            "ThreadLoadedList",
            "ThreadRead",
            "ThreadResume",
            "ThreadStart",
            "TurnInterrupt",
            "TurnStart",
            "TurnSteer",
        ] {
            definitions.insert(format!("{name}Params"), json!({"type":"object"}));
            definitions.insert(format!("{name}Response"), json!({"type":"object"}));
        }
        let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))
                .unwrap_or_else(|error| panic!("JSON: {error}")),
        )]))
        .unwrap_or_else(|error| panic!("bundle: {error}"));
        let schemas = Arc::new(
            NativePayloadSchemas::from_bundle(&bundle)
                .unwrap_or_else(|error| panic!("schemas: {error}")),
        );
        let generation: collaboration_protocol::CodexGeneration = serde_json::from_value(
            json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
        )
        .unwrap_or_else(|error| panic!("generation: {error}"));
        let (client, server) =
            tokio::net::UnixStream::pair().unwrap_or_else(|error| panic!("pair: {error}"));
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let fixture = tokio::spawn(async move {
            let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let frame = server
                .next()
                .await
                .unwrap_or_else(|| panic!("request"))
                .unwrap_or_else(|error| panic!("frame: {error}"));
            let mut request: Value = serde_json::from_str(
                frame
                    .to_text()
                    .unwrap_or_else(|error| panic!("text: {error}")),
            )
            .unwrap_or_else(|error| panic!("request JSON: {error}"));
            if !explicit_choice {
                // The source thread is read once, before the fork is dispatched.
                assert_eq!(request["method"], "thread/read");
                assert_eq!(request["params"]["threadId"], "source-thread");
                assert_eq!(request["params"]["includeTurns"], false);
                server
                .send(Message::Text(
                    json!({"id":request["id"],"result":{"thread":{"id":"source-thread","model":"gpt-6-astra","reasoningEffort":"high"}}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap_or_else(|error| panic!("source read: {error}"));
                let frame = server
                    .next()
                    .await
                    .unwrap_or_else(|| panic!("fork request"))
                    .unwrap_or_else(|error| panic!("fork frame: {error}"));
                request = serde_json::from_str(
                    frame
                        .to_text()
                        .unwrap_or_else(|error| panic!("fork text: {error}")),
                )
                .unwrap_or_else(|error| panic!("fork JSON: {error}"));
            }
            assert_eq!(request["method"], "thread/fork");
            assert_eq!(request["params"]["threadId"], "source-thread");
            assert_eq!(request["params"]["excludeTurns"], true);
            assert_eq!(request["params"]["cwd"], "/work/project");
            assert_eq!(request["params"]["model"], "gpt-6-astra");
            assert_eq!(
                request["params"]["config"]["model_reasoning_effort"],
                "high"
            );
            assert_eq!(request["params"]["allowProviderModelFallback"], false);
            assert_eq!(request["params"]["threadSource"], "user");
            assert_eq!(request["params"]["permissions"], "router-workspace-write");
            assert!(request["params"].get("sandbox").is_none());
            assert!(request["params"].get("approvalPolicy").is_none());
            assert_eq!(request["params"]["approvalsReviewer"], "auto_review");
            let mut sandbox = applied_router_sandbox(&request);
            sandbox["writableRoots"]
                .as_array_mut()
                .unwrap()
                .push(json!("/desktop/visualizations/fork"));
            server
            .send(Message::Text(
                json!({
                    "id": request["id"],
                    "result": {
                        "cwd": "/work/project",
                        "model": "gpt-6-astra",
                        "approvalPolicy": "on-request",
                        "approvalsReviewer": "auto_review",
                        "activePermissionProfile":{"id":"router-workspace-write","extends":":workspace"},
                        "sandbox":sandbox,
                        "thread": {
                            "id": "forked-thread",
                            "cwd": "/work/project",
                            "status": {"type": "idle"},
                            "turns": []
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap_or_else(|error| panic!("send: {error}"));
        });

        let scratch_scopes =
            Arc::new(crate::recording_scratch_scopes::RecordingScratchScopes::default());
        let session = AcpSessionBinding::create(
        &mut catalog,
        SessionSetupInputs {
actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: Arc::clone(&scratch_scopes) as Arc<dyn codex_acp_adapter::ScratchScopeRegister>,
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            connection,
            schemas,
            generation,
            params: json!({
                "cwd": "/work/project",
                "mcpServers": [],
                "_meta": {
                    "codexRouter": if explicit_choice { json!({
                        "model": "gpt-6-astra",
                        "effort": "high",
                        "access": "workspace-write",
                        "scratchScope":"session-00000000-0000-4000-8000-000000000099",
                        "scratchPath":TEST_SCRATCH,
                        "createdBy":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"},
                        "approver":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"},
                        "forkThreadId": "source-thread"
                    }) } else { json!({
                        "access": "workspace-write",
                        "scratchScope":"session-00000000-0000-4000-8000-000000000099",
                        "scratchPath":TEST_SCRATCH,
                        "createdBy":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"},
                        "approver":{"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"creator"},
                        "forkThreadId": "source-thread"
                    }) }
                }
            }),
        },
    )
    .await
    .unwrap_or_else(|error| panic!("fork: {error}"));
        fixture
            .await
            .unwrap_or_else(|error| panic!("fixture: {error}"));
        assert_eq!(session.session_id(), "forked-thread");
        assert_eq!(
            session.new_session_result()["_meta"]["codexRouter"]["permissionDifferences"],
            json!(["writableRoots"])
        );
        // R3: native read back a difference, so the session reports its access
        // rather than auto, and why.
        assert_eq!(
            session.new_session_result()["_meta"]["codexRouter"]["permissionMode"],
            json!({"access":"workspace-write","actual":"workspace-write","reason":"autoNotApplied"})
        );
        use crate::recording_scratch_scopes::ScratchScopeEvent::{Closed, Opened};
        let scope = std::path::PathBuf::from(TEST_SCRATCH);
        assert_eq!(
            scratch_scopes.events(),
            vec![Opened(scope.clone())],
            "a created session holds its scratch scope open"
        );
        drop(session);
        assert_eq!(
            scratch_scopes.events(),
            vec![Opened(scope.clone()), Closed(scope)],
            "dropping the binding closes its scratch scope"
        );
    }
}
