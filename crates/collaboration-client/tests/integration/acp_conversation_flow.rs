use collaboration_client::CollaborationAccess;
use collaboration_client::{
    AcpConversation, ConversationClient, ConversationCreatePromptRequest,
    ConversationCreateRequest, ConversationEnd, ConversationEvent, ConversationOperationResult,
    ConversationPromptInput, ConversationPromptRequest, ConversationSettlementDetail,
    ConversationStopReason, ExistingConversationPromptRequest, PublicPromptContent,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_protocol::{MessageDelivery, MessageText, SessionId, SessionRef};
use collaboration_service::ApplicationFixture;
use serde_json::{Value, json};
use std::{os::unix::fs::DirBuilderExt, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

type FixtureResult<TValue> = Result<TValue, Box<dyn std::error::Error + Send + Sync>>;

fn expect_text(frame: &Value, path: &str, expected: &str) -> FixtureResult<()> {
    let actual = frame.pointer(path).and_then(Value::as_str);
    if actual == Some(expected) {
        return Ok(());
    }
    Err(format!("expected {expected:?} at {path}, got {actual:?} in {frame}").into())
}

fn first_prompt_fixture(
    root: &std::path::Path,
    open_method: &'static str,
    prompt_result: Value,
) -> FixtureResult<(
    ServedCollaborationApi,
    tokio::task::JoinHandle<FixtureResult<()>>,
    ConversationCreatePromptRequest,
)> {
    std::fs::DirBuilder::new().mode(0o700).create(root)?;
    let service_id = "00000000-0000-4000-8000-000000000001";
    let endpoint = json!({"serviceId":service_id,"endpointId":"codex-local"});
    let identity=ApplicationFixture::new(service_id,service_id)?.with_endpoints(vec![serde_json::from_value(json!({"endpoint":endpoint,"label":"ACP fixture","availability":{"state":"available","observedAt":"2026-09-06T00:00:00Z"},"channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock","schemaDigest":format!("sha256:{}",collaboration_protocol::ACP_SCHEMA_DIGEST)}]}))?])?;
    let served = ServedCollaborationApi::start(root, identity.build())
        .map_err(|error| format!("serve: {error}"))?;
    let acp = tokio::net::UnixListener::bind(root.join("acp.sock"))?;
    let peer: tokio::task::JoinHandle<FixtureResult<()>> = tokio::spawn(async move {
        let (stream, _) = acp.accept().await?;
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        let opened = if open_method == "session/new" {
            json!({"sessionId":"fresh-thread"})
        } else {
            json!({})
        };
        for (method, result) in [
            (
                "initialize",
                json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}),
            ),
            (open_method, opened),
            ("session/prompt", prompt_result),
        ] {
            let line = lines
                .next_line()
                .await?
                .ok_or("the client closed the connection early")?;
            let frame: Value = serde_json::from_str(&line)?;
            expect_text(&frame, "/method", method)?;
            if method == "session/load" || method == "session/prompt" {
                expect_text(&frame, "/params/sessionId", "fresh-thread")?;
            }
            if method == "session/prompt" {
                expect_text(&frame, "/params/prompt/0/text", "first prompt")?;
                let update = json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"fresh-thread","update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"FIRST_RESULT"}}
                }});
                writer.write_all(format!("{update}\n").as_bytes()).await?;
            }
            let id = frame
                .get("id")
                .ok_or("the client sent a request without an id")?;
            let reply = json!({"jsonrpc":"2.0","id":id,"result":result});
            writer.write_all(format!("{reply}\n").as_bytes()).await?;
        }
        Ok(())
    });
    let sender = SessionRef {
        endpoint: serde_json::from_value(endpoint)?,
        session_id: SessionId::try_from("first-sender".to_owned())?,
    };
    Ok((
        served,
        peer,
        ConversationCreatePromptRequest {
            create: ConversationCreateRequest {
                operation_id: collaboration_protocol::OperationId::generate(),
                endpoint: sender.endpoint.clone(),
                cwd: root.to_owned(),
                session: None,
                fork: None,
                model: Some("gpt-5.6-luna".to_owned()),
                effort: Some("low".to_owned()),
                access: Some("workspace-write".to_owned()),
                created_by: Some(sender.clone()),
                approver: Some(sender.clone()),
                root_message_id: None,
                mode: None,
            },
            prompt: ConversationPromptRequest {
                message: PublicPromptContent::Agent {
                    sender,
                    text: MessageText::try_from("first prompt".to_owned())?,
                },
                effort: Some("low".to_owned()),
                timeout_seconds: 3,
            },
        },
    ))
}

#[tokio::test]
async fn create_and_first_prompt_share_one_connection_and_return_correlated_settlement() {
    let root = std::path::PathBuf::from(format!(
        "/tmp/acp-create-prompt-flow-{}",
        std::process::id()
    ));
    let (served, peer, request) = first_prompt_fixture(
        &root,
        "session/new",
        json!({"stopReason":"end_turn","_meta":{"codex-router/finalReply":{"kind":"available","text":"final answer"}}}),
    ).unwrap();
    let target = prompt_target(&request.create).unwrap();
    let result = AcpConversation::create_and_prompt(
        &CollaborationAccess::api(&root),
        request,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(result.target, target);
    assert_eq!(result.end, ConversationEnd::Completed);
    let encoded_result = serde_json::to_value(&result).expect("result encoding");
    assert_eq!(
        encoded_result["output"],
        json!({"kind":"available","text":"final answer"})
    );
    assert!(encoded_result.get("updates").is_none());
    assert_eq!(
        encoded_result["result"]["stopReason"], "end_turn",
        "the ACP result remains part of the settlement"
    );
    peer.await.unwrap().unwrap();
    served
        .stop()
        .await
        .unwrap_or_else(|error| panic!("service: {error}"));
    std::fs::remove_file(root.join("acp.sock")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

fn refused_turn() -> Value {
    json!({"stopReason":"cancelled","_meta":{
        "codexRouter":{"reasonCode":"interaction_refused","reason":"Requested action unavailable"},
        "codex-router/finalReply":{"kind":"available","text":null}
    }})
}

fn prompt_target(create: &ConversationCreateRequest) -> FixtureResult<SessionRef> {
    Ok(SessionRef {
        endpoint: create.endpoint.clone(),
        session_id: SessionId::try_from("fresh-thread".to_owned())?,
    })
}

#[tokio::test]
async fn refused_turn_keeps_cancellation_and_reason_on_every_acp_prompt_route() {
    enum Route {
        Create,
        Existing,
        Stream,
    }
    for route in [Route::Create, Route::Existing, Route::Stream] {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let root = directory.path().join("service");
        let open_method = match route {
            Route::Create | Route::Stream => "session/new",
            Route::Existing => "session/load",
        };
        let (served, peer, request) =
            first_prompt_fixture(&root, open_method, refused_turn()).unwrap();
        let access = CollaborationAccess::api(&root);
        let cancel = CancellationToken::new();
        let target = prompt_target(&request.create).unwrap();

        let (end, result) = match route {
            Route::Create => {
                let answer = AcpConversation::create_and_prompt(&access, request, cancel)
                    .await
                    .unwrap();
                (answer.end, answer.result)
            }
            Route::Existing => {
                let answer = AcpConversation::prompt_existing(
                    &access,
                    ExistingConversationPromptRequest {
                        target,
                        cwd: root,
                        prompt: request.prompt,
                    },
                    cancel,
                )
                .await
                .unwrap();
                (answer.end, answer.result)
            }
            Route::Stream => {
                let mut client = AcpConversation::connect(&access, target.endpoint.endpoint_id)
                    .await
                    .unwrap();
                let mut receipt = None;
                let (_, end) = client
                    .open_and_prompt(&request.create, request.prompt, cancel, &mut |event| {
                        if let ConversationEvent::PromptResult { end, result, .. } = event {
                            assert_eq!(end, ConversationEnd::Cancelled);
                            assert!(receipt.replace(result).is_none(), "duplicate terminal");
                        }
                        Ok(())
                    })
                    .await
                    .unwrap();
                (end, receipt)
            }
        };

        assert_eq!(end, ConversationEnd::Cancelled);
        assert_eq!(result, Some(refused_turn()));
        peer.await.unwrap().unwrap();
        served.stop().await.unwrap();
    }
}

#[tokio::test]
async fn public_codex_prompt_preserves_each_acp_stop_reason_in_its_settlement() {
    for (reason, expected) in [
        ("cancelled", ConversationStopReason::Cancelled),
        ("end_turn", ConversationStopReason::Completed),
        ("max_tokens", ConversationStopReason::MaxTokens),
        ("max_turn_requests", ConversationStopReason::MaxTurnRequests),
        ("refusal", ConversationStopReason::Refusal),
    ] {
        let reply = if reason == "cancelled" {
            refused_turn()
        } else {
            json!({"stopReason":reason})
        };
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let root = directory.path().join("service");
        let (served, peer, request) =
            first_prompt_fixture(&root, "session/load", reply.clone()).unwrap();
        let target = prompt_target(&request.create).unwrap();
        let client =
            ConversationClient::connect(&CollaborationAccess::api(&root), &target.endpoint)
                .await
                .unwrap();
        let input = ConversationPromptInput {
            target: target.clone(),
            working_directory: Some(root),
            requested_by: request.create.created_by.unwrap().into(),
            message: request.prompt.message,
            effort: request.prompt.effort,
            delivery: MessageDelivery::Auto,
            operation_id: None,
            generation: None,
            approver: None,
        };

        let timeout = Duration::from_secs(request.prompt.timeout_seconds);
        let outcome = client
            .prompt(input, timeout, CancellationToken::new())
            .await
            .unwrap();

        let ConversationOperationResult::Completed { settlement, .. } = outcome else {
            panic!("expected a terminal settlement for {reply}");
        };
        assert_eq!(settlement.target, target);
        assert_eq!(settlement.stop_reason, Some(expected), "{reply}");
        let ConversationSettlementDetail::CodexPrompt {
            result,
            permission_required,
            ..
        } = settlement.detail
        else {
            panic!("expected a Codex prompt receipt");
        };
        assert!(!permission_required);
        assert_eq!(result, Some(reply));
        peer.await.unwrap().unwrap();
        served.stop().await.unwrap();
    }
}

#[tokio::test]
async fn create_and_first_prompt_backend_rejection_retains_created_target() {
    let root = std::path::PathBuf::from(format!(
        "/tmp/acp-create-prompt-rejection-{}",
        std::process::id()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let service_id = "00000000-0000-4000-8000-000000000003";
    let endpoint = json!({"serviceId":service_id,"endpointId":"codex-local"});
    let identity=ApplicationFixture::new(service_id,service_id).unwrap().with_endpoints(vec![serde_json::from_value(json!({"endpoint":endpoint,"label":"ACP rejection fixture","availability":{"state":"available","observedAt":"2026-09-06T00:00:00Z"},"channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock","schemaDigest":format!("sha256:{}",collaboration_protocol::ACP_SCHEMA_DIGEST)}]})).unwrap()]).unwrap();
    let served = ServedCollaborationApi::start(&root, (identity).build())
        .unwrap_or_else(|error| panic!("serve: {error}"));
    let acp = tokio::net::UnixListener::bind(root.join("acp.sock")).unwrap();
    let peer = tokio::spawn(async move {
        let (stream, _) = acp.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}})).as_bytes()).await.unwrap();
        let create: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(create["method"], "session/new");
        writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":create["id"],"result":{"sessionId":"created-before-rejection"}})).as_bytes()).await.unwrap();
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(
            prompt.pointer("/params/sessionId").and_then(Value::as_str),
            Some("created-before-rejection")
        );
        assert_eq!(
            prompt
                .pointer("/params/prompt/0/text")
                .and_then(Value::as_str),
            Some("valid first prompt")
        );
        writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":prompt["id"],"error":{"code":-32603,"message":"backend rejected first prompt","data":{"phase":"prompt"}}})).as_bytes()).await.unwrap();
    });
    let endpoint_ref: collaboration_protocol::EndpointRef =
        serde_json::from_value(endpoint).unwrap();
    let sender: collaboration_protocol::SessionRef =
        serde_json::from_value(json!({"endpoint":endpoint_ref,"sessionId":"sender"})).unwrap();
    let error = AcpConversation::create_and_prompt(
        &CollaborationAccess::api(&root),
        ConversationCreatePromptRequest {
            create: ConversationCreateRequest {
                operation_id: collaboration_protocol::OperationId::generate(),
                endpoint: sender.endpoint.clone(),
                cwd: root.clone(),
                session: None,
                fork: None,
                model: Some("gpt-5.6-luna".to_owned()),
                effort: Some("low".to_owned()),
                access: Some("workspace-write".to_owned()),
                created_by: Some(sender.clone()),
                approver: Some(sender.clone()),
                root_message_id: None,
                mode: None,
            },
            prompt: ConversationPromptRequest {
                message: PublicPromptContent::Agent {
                    sender,
                    text: MessageText::try_from("valid first prompt".to_owned()).unwrap(),
                },
                effort: Some("low".to_owned()),
                timeout_seconds: 3,
            },
        },
        CancellationToken::new(),
    )
    .await
    .expect_err("backend prompt rejection must be returned");
    let (failure, target, turn_id) = error.into_parts();
    let target = target.expect("created target retained");
    assert_eq!(
        String::from(target.session_id.clone()),
        "created-before-rejection"
    );
    assert_eq!(failure.code, Some(-32603));
    assert_eq!(
        failure.effect,
        collaboration_protocol::OperationEffect::Unknown
    );
    assert!(turn_id.is_none());
    peer.await.unwrap();
    served
        .stop()
        .await
        .unwrap_or_else(|error| panic!("service: {error}"));
    std::fs::remove_file(root.join("acp.sock")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

mod aggregate_prompt_outputs {
    #[tokio::test]
    async fn aggregate_existing_prompt_handles_missing_reply_and_history_setup_failure() {
        crate::acp_aggregate_prompt_outputs_test::aggregate_existing_prompt_handles_missing_reply_and_history_setup_failure().await;
    }

    #[tokio::test]
    async fn aggregate_prompt_does_not_retain_more_than_one_thousand_updates() {
        crate::acp_aggregate_prompt_outputs_test::aggregate_prompt_does_not_retain_more_than_one_thousand_updates().await;
    }
}

#[tokio::test]
async fn reusable_acp_client_orders_load_updates_and_detaches_on_caller_cancel() {
    // Arrange: actual Unix discovery and a deterministic independent ACP peer.
    let root = std::path::PathBuf::from(format!("/tmp/acp-client-flow-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let endpoint = json!({"serviceId":id,"endpointId":"codex-local"});
    let identity=ApplicationFixture::new(id,id).unwrap().with_endpoints(vec![serde_json::from_value(json!({"endpoint":endpoint,"label":"ACP fixture","availability":{"state":"available","observedAt":"2026-09-06T00:00:00Z"},"channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock","schemaDigest":format!("sha256:{}",collaboration_protocol::ACP_SCHEMA_DIGEST)}]})).unwrap()]).unwrap();
    let served = ServedCollaborationApi::start(&root, (identity).build())
        .unwrap_or_else(|error| panic!("serve: {error}"));
    let acp = tokio::net::UnixListener::bind(root.join("acp.sock")).unwrap();
    let (prompt_started, receive_started) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (stream, _) = acp.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        for (method, result) in [
            (
                "initialize",
                json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}),
            ),
            ("session/load", json!({})),
        ] {
            let frame: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(frame["method"], method);
            if method == "session/load" {
                assert!(
                    frame
                        .pointer("/params/_meta/codex-router~1replayHistory")
                        .is_none(),
                    "streaming load must retain adapter history replay"
                );
                let expected = json!({"endpoint":endpoint,"sessionId":"owned"});
                if frame.pointer("/params/_meta/router/sessionRef") != Some(&expected) {
                    writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32602,"message":"ACP Session endpoint unknown; include _meta.router.sessionRef"}})).as_bytes()).await.unwrap();
                    return;
                }
                writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"owned","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"history"}}}})).as_bytes()).await.unwrap();
            }
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({"jsonrpc":"2.0","id":frame["id"],"result":result})
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        writer.write_all(format!("{}\n",json!({"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"owned","toolCall":{"toolCallId":"tool1","title":"Fixture action"},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}})).as_bytes()).await.unwrap();
        let permission: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(permission["id"], 7);
        assert_eq!(permission["result"]["outcome"]["outcome"], "cancelled");
        writer
            .write_all(
                format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        let _signalled = prompt_started.send(());
        assert!(
            tokio::time::timeout(Duration::from_secs(2), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .is_none(),
            "caller detaches without session/cancel"
        );
    });
    // Act: client initialization, load buffering, permission denial, same-connection cancellation.
    let mut client = AcpConversation::connect(
        &CollaborationAccess::api(&root),
        "codex-local".to_owned().try_into().unwrap(),
    )
    .await
    .unwrap();
    let mut events = Vec::new();
    let mut emit = |event| {
        events.push(event);
        Ok(())
    };
    client
        .open_session(
            &ConversationCreateRequest {
                operation_id: collaboration_protocol::OperationId::generate(),
                endpoint: client.endpoint().clone(),
                cwd: root.clone(),
                session: Some(SessionId::try_from("owned".to_owned()).unwrap()),
                fork: None,
                model: None,
                effort: Some("medium".to_owned()),
                access: None,
                created_by: None,
                approver: None,
                root_message_id: None,
                mode: None,
            },
            &mut emit,
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .prompt_and_wait(
                ConversationPromptRequest {
                    message: PublicPromptContent::HumanUser {
                        text: MessageText::try_from("question".to_owned()).unwrap(),
                    },
                    effort: Some("medium".to_owned()),
                    timeout_seconds: 3,
                },
                CancellationToken::new(),
                &mut emit
            )
            .await
            .unwrap(),
        ConversationEnd::Completed
    );
    let cancel = CancellationToken::new();
    let cancel_after_start = cancel.clone();
    let canceller = tokio::spawn(async move {
        receive_started.await.unwrap();
        cancel_after_start.cancel();
    });
    assert_eq!(
        client
            .prompt_and_wait(
                ConversationPromptRequest {
                    message: PublicPromptContent::HumanUser {
                        text: MessageText::try_from("cancel this".to_owned()).unwrap(),
                    },
                    effort: Some("medium".to_owned()),
                    timeout_seconds: 3,
                },
                cancel,
                &mut emit
            )
            .await
            .unwrap(),
        ConversationEnd::Detached
    );
    canceller.await.unwrap();
    let already_cancelled = CancellationToken::new();
    already_cancelled.cancel();
    assert_eq!(
        client
            .prompt(
                "must not submit",
                Some("medium"),
                Duration::from_secs(3),
                already_cancelled,
                &mut emit
            )
            .await
            .unwrap(),
        ConversationEnd::Cancelled
    );
    drop(client);
    peer.await.unwrap();
    served
        .stop()
        .await
        .unwrap_or_else(|error| panic!("service: {error}"));
    // Assert: setup updates appear only after ready; callback and terminals are explicit.
    assert!(matches!(
        events.first(),
        Some(ConversationEvent::SessionReady(_))
    ));
    assert!(matches!(
        events.get(1),
        Some(ConversationEvent::SessionUpdate { .. })
    ));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ConversationEvent::PermissionRequired(_)))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ConversationEvent::PromptResult { .. }))
            .count(),
        1
    );
    std::fs::remove_file(root.join("acp.sock")).unwrap();
    std::fs::remove_dir(root).unwrap();
}
