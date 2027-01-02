use super::*;
use codex_acp_adapter::test_support::native_approval_peer::NativeApprovalPeer;
use codex_acp_adapter::{CodexSessionAccess, RouterThreadServers};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, OperationId,
};
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use router_clock::{ClockNow, ManualClock};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

struct ManagedThread;
impl CodexSessionAccess for ManagedThread {
    fn refuse_unproven(&self, _: OperationId) -> ConversationOperationFailure {
        panic!("unexpected create")
    }
    fn require_open<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailureKind>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn restore<'a>(&'a self, thread: &'a str) -> BoxFuture<'a, std::io::Result<()>> {
        assert_eq!(thread, "managed");
        Box::pin(std::future::ready(Ok(())))
    }
    fn thread_servers<'a>(
        &'a self,
        thread: &'a str,
    ) -> BoxFuture<'a, std::io::Result<Option<RouterThreadServers>>> {
        assert_eq!(thread, "managed");
        Box::pin(std::future::ready(Ok(Some(RouterThreadServers {
            grant: Some(codex_acp_adapter::RouterThreadGrant {
                access: collaboration_protocol::RouterAccess::WriteRestricted,
                working_directory: "/work".into(),
                scratch_folder: "/scratch/thread".into(),
            }),
            servers: vec![],
            settings: Default::default(),
        }))))
    }
}

fn test_schemas(guardian_supported: bool) -> NativePayloadSchemas {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadStart",
        "ThreadRead",
        "ThreadResume",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadTurnsList",
    ] {
        for suffix in ["Params", "Response"] {
            definitions.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    if guardian_supported {
        // Codex exports event as opaque JSON. Enforce the assessment fields at this boundary too.
        definitions.insert("ThreadApproveGuardianDeniedActionParams".into(), json!({
            "type":"object", "required":["threadId","event"], "additionalProperties":false,
            "properties":{
                "threadId":{"type":"string","minLength":1},
                "event":{
                    "type":"object",
                    "required":["id","turn_id","status","started_at_ms","completed_at_ms","decision_source","action"],
                    "properties":{
                        "id":{"type":"string","minLength":1},
                        "turn_id":{"type":"string","minLength":1},
                        "status":{"const":"denied"},
                        "decision_source":{"const":"agent"},
                        "started_at_ms":{"type":"integer"},
                        "completed_at_ms":{"type":"integer"},
                        "action":{"type":"object","required":["type"]}
                    }
                }
            }
        }));
        definitions.insert(
            "ThreadApproveGuardianDeniedActionResponse".into(),
            json!({"type":"object"}),
        );
    }
    let doc = json!({"definitions":{
        "v2":definitions,
        "ServerRequest":{"type":"object","required":["id","method"]},
        "ServerNotification":{"type":"object","required":["method","params"],
            "properties":{"method":{"const":"turn/completed"}}}
    }});
    let bundle = codex_native_integration::NativeSchemaBundle::from_documents(
        std::collections::BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&doc).unwrap(),
        )]),
    )
    .unwrap();
    NativePayloadSchemas::from_bundle(&bundle).unwrap()
}

#[tokio::test]
async fn guardian_rpc_rejects_incomplete_assessments_before_dispatch() {
    let schemas = test_schemas(true);
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let mut connection = Connection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    drop(server);
    assert!(schemas.supports_operation(Op::ApproveGuardianDeniedAction));
    let event = approval_command().event;
    for invalid in [
        json!({"threadId":"managed","event":{"id":"review","status":"denied"}}),
        json!({"threadId":"managed"}),
        json!({"event":event}),
        json!({"threadId":"","event":event}),
        json!({"threadId":"managed","event":event,"unexpected":true}),
    ] {
        let result = connection
            .request_validated(&schemas, Op::ApproveGuardianDeniedAction, invalid)
            .await;
        assert!(matches!(result, Err(Error::InvalidInput)), "{result:?}");
    }
}

fn approval_command() -> GuardianApprovalCommand {
    GuardianApprovalCommand {
        generation: serde_json::from_value(
            json!({"serviceEpoch":"01960000-0000-7000-8000-000000000003","generation":1}),
        )
        .unwrap(),
        thread_id: "managed".into(),
        turn_id: "old".into(),
        review_id: "review".into(),
        action_summary: "file edit".into(),
        event: json!({
            "id":"review","turn_id":"old","status":"denied","decision_source":"agent",
            "started_at_ms":1,"completed_at_ms":2,
            "action":{"type":"apply_patch","cwd":"/work","files":["notes"]}
        }),
    }
}

const RESUMED_TURN: &str = "01960000-0000-7000-8000-000000000004";

#[tokio::test]
async fn execute_refuses_stale_generation_and_missing_schema_before_connecting() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("backend.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let holder = UnmaterializedThreadHolder::with_managed_access(Arc::new(ManagedThread));
    let clock = ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap());
    let command = approval_command();
    for (generation, supported, stage) in [(2_u64, true, "stale generation"), (1, false, "schema")]
    {
        let gate = NativeGenerationGate::default();
        let mut current = command.generation.clone();
        current.generation = generation.try_into().unwrap();
        let schemas = test_schemas(supported);
        assert!(schemas.supports_server_messages());
        assert_eq!(
            schemas.supports_operation(Op::ApproveGuardianDeniedAction),
            supported
        );
        gate.activate(current, path.clone(), Some(Arc::new(schemas)))
            .unwrap();

        let result = tokio::select! {
            biased;
            _ = listener.accept() => panic!("connected before checking {stage}"),
            result = execute(&holder, &gate, &clock, &command, CancellationToken::new()) => result,
        };
        assert!(
            matches!(result, Err((actual, Error::Unavailable)) if actual == stage),
            "{result:?}"
        );
    }
}

type PeerSocket = WebSocketStream<UnixStream>;

async fn receive_request(wire: &mut PeerSocket, method: &str) -> Value {
    let frame = wire.next().await.unwrap().unwrap();
    let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(request["method"], method);
    request
}

async fn send_reply(wire: &mut PeerSocket, request: &Value, result: Value) {
    let reply = json!({"id":request["id"], "result":result});
    wire.send(Message::text(reply.to_string())).await.unwrap();
}

async fn resume_idle_thread(listener: UnixListener) -> Delivery<PeerSocket> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut wire = tokio_tungstenite::accept_async(stream).await.unwrap();
    let init = receive_request(&mut wire, "initialize").await;
    send_reply(&mut wire, &init, json!({})).await;
    receive_request(&mut wire, "initialized").await;
    for method in [
        "thread/read",
        "thread/resume",
        "thread/approveGuardianDeniedAction",
        "thread/read",
        "turn/start",
    ] {
        let request = receive_request(&mut wire, method).await;
        assert_eq!(request["params"]["threadId"], "managed");
        let result = match method {
            "thread/read" | "thread/resume" => {
                json!({"thread":{"id":"managed","status":{"type":"idle"}}})
            }
            "thread/approveGuardianDeniedAction" => json!({}),
            "turn/start" => json!({"turn":{"id":RESUMED_TURN}}),
            _ => panic!("unexpected method {method}"),
        };
        send_reply(&mut wire, &request, result).await;
    }
    Ok(wire)
}

#[tokio::test]
async fn execute_registers_resumed_turn_and_routes_denial_before_strict_validation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("backend.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let holder = UnmaterializedThreadHolder::with_managed_access(Arc::new(ManagedThread));
    let mut custody = NativeApprovalPeer::attach(holder.approvals(), clock.clone());
    let (dispatcher, mut commands) = tokio::sync::mpsc::unbounded_channel();
    holder
        .approvals()
        .attach_guardian_dispatcher(dispatcher)
        .unwrap();
    let gate = NativeGenerationGate::default();
    let schemas = Arc::new(test_schemas(true));
    let command = approval_command();
    gate.activate(command.generation.clone(), path, Some(schemas.clone()))
        .unwrap();

    let ((), mut wire) = tokio::try_join!(
        execute(
            &holder,
            &gate,
            clock.as_ref(),
            &command,
            CancellationToken::new()
        ),
        resume_idle_thread(listener),
    )
    .unwrap();
    let claim = || {
        holder
            .approvals()
            .accept_turn(&command.generation, "managed", RESUMED_TURN)
    };
    assert!(
        claim().is_none(),
        "the resumed turn must already have a reader"
    );

    let notice = denial(
        "follow-up",
        json!({"type":"command","source":"shell","command":"pwd","cwd":"/work"}),
    );
    let completed = json!({"method":"turn/completed","params":{"threadId":"managed","turn":{"id":RESUMED_TURN,"status":"completed"}}});
    assert!(!schemas.validates_server_message(&notice));
    assert!(schemas.validates_server_message(&completed));
    for message in [notice, completed] {
        wire.send(Message::text(message.to_string())).await.unwrap();
    }
    // EOF rather than a valid completion would leave an orphan marker.
    drop(wire);
    holder.drain_host_tasks().await;
    assert!(claim().is_some(), "completion must release the reader");
    let ask = custody.asks.try_recv().unwrap();
    assert_eq!(ask.scope().turn_id().as_str(), RESUMED_TURN);
    assert!(custody.asks.try_recv().is_err());
    let _ = custody.decide(&ask, 1);
    let routed = commands.try_recv().unwrap();
    assert_eq!(routed.review_id, "follow-up");
    assert_eq!(routed.event["action"]["command"], "pwd");
}

fn denial(review: &str, action: Value) -> Value {
    json!({"method":"item/autoApprovalReview/completed","params":{
        "threadId":"managed","turnId":RESUMED_TURN,"reviewId":review,
        "review":{"status":"denied"},"action":action,"startedAtMs":11,"completedAtMs":19
    }})
}

#[tokio::test]
async fn guardian_executor_times_out_a_stalled_delivery_then_dispatches_again_and_stops() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("backend.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let holder = Arc::new(UnmaterializedThreadHolder::with_managed_access(Arc::new(
        ManagedThread,
    )));
    let mut custody = NativeApprovalPeer::attach(holder.approvals(), clock.clone());
    let generation = approval_command().generation;
    let gate = NativeGenerationGate::default();
    gate.activate(generation.clone(), path, Some(Arc::new(test_schemas(true))))
        .unwrap();
    let shutdown = CancellationToken::new();
    start_guardian_executor(&holder, gate, clock.clone(), shutdown.clone()).unwrap();
    let mut turn = holder
        .approvals()
        .accept_turn(&generation, "managed", RESUMED_TURN)
        .unwrap();
    for review in ["stalled", "next"] {
        let notice = denial(
            review,
            json!({"type":"command","source":"shell","command":"pwd","cwd":"/work"}),
        );
        assert!(codex_acp_adapter::CodexTurn::observe_guardian_review(
            Some(&mut turn),
            &notice
        ));
        let ask = custody.asks.try_recv().unwrap();
        let _ = custody.decide(&ask, 1);
    }

    // Leave the first peer connected without answering its initialization.
    let (stream, _) = listener.accept().await.unwrap();
    let mut stalled = tokio_tungstenite::accept_async(stream).await.unwrap();
    receive_request(&mut stalled, "initialize").await;
    let deadline = clock.monotonic_now().after(Duration::from_secs(60));
    assert!(clock.has_not_due_check_now(deadline));
    clock.advance(Duration::from_secs(59)).unwrap();
    clock.not_due_check_now(deadline).await;
    clock.advance(Duration::from_secs(1)).unwrap();

    let (stream, _) = listener.accept().await.unwrap();
    let mut next = tokio_tungstenite::accept_async(stream).await.unwrap();
    let init = receive_request(&mut next, "initialize").await;
    send_reply(&mut next, &init, json!({})).await;
    receive_request(&mut next, "initialized").await;
    let read = receive_request(&mut next, "thread/read").await;
    send_reply(
        &mut next,
        &read,
        json!({"thread":{"id":"managed","status":{"type":"active"}}}),
    )
    .await;
    let approval = receive_request(&mut next, "thread/approveGuardianDeniedAction").await;
    assert_eq!(approval["params"]["event"]["id"], "next");
    assert!(!holder.host_tasks().is_empty());
    shutdown.cancel();
    holder.drain_host_tasks().await;
    assert!(holder.host_tasks().is_empty());
    assert!(clock.active_waits().is_empty());
}

#[tokio::test]
async fn all_seven_translated_guardian_actions_pass_native_request_validation() {
    let schemas = test_schemas(true);
    let registry = codex_acp_adapter::CodexApprovals::default();
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let mut custody = NativeApprovalPeer::attach(&registry, clock);
    let (dispatcher, mut commands) = tokio::sync::mpsc::unbounded_channel();
    registry.attach_guardian_dispatcher(dispatcher).unwrap();
    let mut turn = registry
        .accept_turn(&approval_command().generation, "managed", RESUMED_TURN)
        .unwrap();
    let (client, server) = UnixStream::pair().unwrap();
    let mut connection = Connection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    let mut wire = WebSocketStream::from_raw_socket(server, Role::Server, None).await;

    for (expected, action) in [
        (
            "command",
            json!({"type":"command","source":"unifiedExec","command":"pwd","cwd":"/work"}),
        ),
        (
            "execve",
            json!({"type":"execve","source":"shell","program":"pwd","argv":[],"cwd":"/work"}),
        ),
        (
            "write_stdin",
            json!({"type":"writeStdin","approvalId":"a","processId":"p","stdin":"s","cwd":"/work"}),
        ),
        (
            "apply_patch",
            json!({"type":"applyPatch","cwd":"/work","files":["notes"]}),
        ),
        (
            "network_access",
            json!({"type":"networkAccess","target":"example.org","host":"example.org","protocol":"https","port":443}),
        ),
        (
            "mcp_tool_call",
            json!({"type":"mcpToolCall","server":"test","toolName":"list"}),
        ),
        (
            "request_permissions",
            json!({"type":"requestPermissions","permissions":{"fileSystem":{"read":["/work"]}}}),
        ),
    ] {
        let notice = denial(expected, action);
        assert!(codex_acp_adapter::CodexTurn::observe_guardian_review(
            Some(&mut turn),
            &notice
        ));
        let ask = custody.asks.try_recv().unwrap();
        let _ = custody.decide(&ask, 1);
        let translated = commands.try_recv().unwrap();
        let params = json!({"threadId":translated.thread_id,"event":translated.event});
        let peer = async {
            let request = receive_request(&mut wire, "thread/approveGuardianDeniedAction").await;
            let event = &request["params"]["event"];
            assert_eq!(event["turn_id"], RESUMED_TURN);
            assert_eq!(event["id"], expected);
            assert_eq!(event["action"]["type"], expected);
            match expected {
                "write_stdin" => assert_eq!(event["action"]["cwd"], "file:///work"),
                "command" | "execve" | "apply_patch" => assert_eq!(event["action"]["cwd"], "/work"),
                _ => assert!(event["action"].get("cwd").is_none()),
            }
            eprintln!("Guardian assessment: {event}");
            send_reply(&mut wire, &request, json!({})).await;
            Ok::<_, Error>(())
        };
        tokio::try_join!(
            connection.request_validated(&schemas, Op::ApproveGuardianDeniedAction, params),
            peer
        )
        .unwrap();
    }
}

#[tokio::test]
async fn approval_precedes_one_nudge_and_only_a_confirmed_end_allows_start_after_steer() {
    for (initial, reject, after, expected) in [
        ("idle", false, "idle", Some("new")),
        ("notLoaded", false, "idle", Some("new")),
        ("active", false, "active", None),
        ("active", true, "idle", Some("new")),
        ("active", true, "active", None),
    ] {
        let holder = UnmaterializedThreadHolder::with_managed_access(Arc::new(ManagedThread));
        let clock = router_clock::ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap());
        let schemas = test_schemas(true);
        let command = approval_command();
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let mut connection = Connection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let mut delivery = GuardianDelivery {
            holder: &holder,
            clock: &clock,
            command: &command,
            schemas: &schemas,
            connection: &mut connection,
        };
        let peer = async {
            let mut wire = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let mut methods = vec!["thread/read"];
            if initial != "active" {
                methods.push("thread/resume");
            }
            methods.extend(["thread/approveGuardianDeniedAction", "thread/read"]);
            if initial == "active" {
                methods.extend(["thread/turns/list", "turn/steer"]);
                if reject {
                    methods.push("thread/read");
                }
                if expected.is_some() {
                    methods.push("thread/resume");
                }
            }
            if expected.is_some() {
                methods.push("turn/start");
            }
            let mut state = initial;
            for method in methods {
                let frame = wire.next().await.unwrap().unwrap();
                let req: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(req["method"], method);
                let params = &req["params"];
                assert_eq!(params["threadId"], "managed");
                let mut reply = json!({"id":req["id"]});
                let result = match method {
                    "thread/read" => json!({"thread":{"id":"managed","status":{"type":state}}}),
                    "thread/resume" => {
                        assert_eq!(params["permissions"], "router-write-restricted");
                        assert_eq!(params["approvalsReviewer"], "auto_review");
                        state = "idle";
                        json!({"thread":{"id":"managed","status":{"type":state}}})
                    }
                    "thread/approveGuardianDeniedAction" => {
                        assert_eq!(params["event"], command.event);
                        json!({})
                    }
                    "thread/turns/list" => json!({"data":[{"id":"running","status":"inProgress"}]}),
                    "turn/steer" => {
                        assert_eq!(params["expectedTurnId"], "running");
                        if reject {
                            state = after;
                            reply["error"] = json!({"code":-32600,"message":"turn ended"});
                        }
                        json!({"turnId":"running"})
                    }
                    "turn/start" => {
                        assert_eq!(params["approvalsReviewer"], "auto_review");
                        assert!(params["input"][0]["text"].as_str().unwrap().contains(
                            "requesting the same escalated permissions if it requires running outside the sandbox"
                        ));
                        assert!(
                            params["input"][0]["text"]
                                .as_str()
                                .unwrap()
                                .contains("file edit")
                        );
                        json!({"turn":{"id":"new"}})
                    }
                    _ => panic!("unexpected method {method}"),
                };
                if reply.get("error").is_none() {
                    reply["result"] = result;
                }
                wire.send(Message::text(reply.to_string())).await.unwrap();
            }
        };
        let (outcome, ()) = tokio::join!(delivery.submit(), peer);
        if reject && after == "active" {
            assert!(matches!(outcome, Err(("steer race", _))));
        } else {
            assert_eq!(outcome.unwrap().as_deref(), expected);
        }
    }
}
