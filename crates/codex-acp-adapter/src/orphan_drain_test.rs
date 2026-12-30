use super::{THREAD, TURN};
use crate::orphan_drain::DrainContext;
use crate::{
    AcpSchemaCatalog, AcpSessionBinding, CodexApprovals, SessionSetupError, SessionSetupInputs,
    test_support::{
        conversation_operation_recorder::AcceptingConversationRecorder,
        recording_scratch_scopes::RecordingScratchScopes,
    },
};
use codex_native_integration::{
    NativePayloadSchemas, NativeProtocolConnection, NativeSchemaBundle,
};
use collaboration_protocol::CodexGeneration;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use tokio::net::UnixStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const OTHER: &str = "019f0000-0000-7000-8000-000000000003";
type Wire = WebSocketStream<UnixStream>;

#[path = "prompt_approval_wire_test.rs"]
mod prompt_approval_wire;

fn generation() -> CodexGeneration {
    serde_json::from_value(json!({"serviceEpoch":THREAD,"generation":1})).unwrap()
}

fn context() -> DrainContext {
    DrainContext {
        approvals: CodexApprovals::default(),
        tasks: TaskTracker::new(),
        retired: CancellationToken::new(),
    }
}

fn orphan(ctx: &DrainContext) {
    let mut reader = ctx
        .approvals
        .accept_turn(&generation(), THREAD, TURN)
        .unwrap();
    reader.connection_lost();
}

async fn send(wire: &mut Wire, value: Value) {
    wire.send(Message::text(value.to_string())).await.unwrap();
}

async fn read(wire: &mut Wire) -> Value {
    serde_json::from_str(wire.next().await.unwrap().unwrap().to_text().unwrap()).unwrap()
}

fn command(id: Value) -> Value {
    json!({"id":id,"method":"item/commandExecution/requestApproval",
        "params":{"threadId":THREAD,"turnId":TURN,"itemId":"call","command":"private"}})
}

async fn load(ctx: &DrainContext, active: Option<&str>) -> Wire {
    resume(ctx, active, None).await.1
}

// Reply to resume before offering any replay, exactly as a running Codex thread does.
async fn resume(
    ctx: &DrainContext,
    active: Option<&str>,
    replay: Option<Value>,
) -> (Option<AcpSessionBinding>, Wire) {
    let defs: serde_json::Map<_, _> = [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ]
    .into_iter()
    .flat_map(|op| {
        [
            (format!("{op}Params"), json!({"type":"object"})),
            (format!("{op}Response"), json!({"type":"object"})),
        ]
    })
    .collect();
    let doc = json!({"definitions":{"v2":defs,"ServerRequest":{"type":"object","required":["id","method","params"]},"ServerNotification":{"type":"object","required":["method","params"]}}});
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&doc).unwrap(),
    )]))
    .unwrap();
    let (client, server) = UnixStream::pair().unwrap();
    let mut wire = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let inputs = SessionSetupInputs {
        actor_policy: crate::CreateActorPolicy::LocalSessions,
        connection: NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        ),
        schemas: Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap()),
        generation: generation(),
        params: json!({"sessionId":THREAD,"cwd":"/work","mcpServers":[]}),
        operation_id: None,
        recorder: Arc::new(AcceptingConversationRecorder),
        scratch_scopes: Arc::new(RecordingScratchScopes::default()),
    };
    let mut catalog = AcpSchemaCatalog::load().unwrap();
    let servers = crate::RouterThreadServers {
        grant: None,
        servers: vec![
            json!({"name":"router-session","command":"/bin/bridge","args":["file"],"env":[]}),
        ],
        settings: Default::default(),
    };
    let (result, ()) = tokio::join!(
        AcpSessionBinding::load_existing_guarded(
            &mut catalog,
            inputs,
            None,
            Some(&servers),
            Some(ctx)
        ),
        async {
            let request = read(&mut wire).await;
            assert_eq!(request["method"], "thread/resume");
            assert_eq!(
                request["params"]["config"]["mcp_servers"]["router-session"]["command"],
                "/bin/bridge"
            );
            let (status, turns) = match active {
                Some(id) => (
                    json!({"type":"active","activeFlags":["waitingOnApproval"]}),
                    json!([{"id":id,"status":"inProgress","items":[]}]),
                ),
                None => (json!({"type":"idle"}), json!([])),
            };
            send(&mut wire,json!({"id":request["id"],"result":{"cwd":"/work","thread":{"id":THREAD,"cwd":"/work","status":status,"turns":turns}}})).await;
            if let Some(request) = replay {
                send(&mut wire, request).await;
            }
        }
    );
    if active.is_some() {
        assert!(matches!(result, Err(SessionSetupError::Busy)));
    } else {
        assert!(result.is_ok());
    }
    (result.ok().map(|(session, _)| session), wire)
}

async fn closed_without_reply(wire: &mut Wire) {
    assert!(matches!(
        wire.next().await,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
}

async fn complete(ctx: &DrainContext, wire: &mut Wire) {
    send(wire,json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed"}}})).await;
    ctx.tasks.close();
    ctx.tasks.wait().await;
    closed_without_reply(wire).await;
}

#[tokio::test]
async fn busy_reload_leaves_the_first_readers_wait_and_reply_intact() {
    let (mut reader, custody) = super::fixture();
    let ctx = DrainContext {
        approvals: reader.registry.clone(),
        ..context()
    };
    let crate::CodexAdmission::Waiting(wait) = super::ask(&mut reader, json!(41), "private") else {
        panic!("expected pending approval")
    };
    let (_, mut second) = resume(&ctx, Some(TURN), Some(command(json!(41)))).await;
    closed_without_reply(&mut second).await;
    assert!(ctx.tasks.is_empty());
    assert!(custody.ended.lock().unwrap().is_empty());
    assert_eq!(
        custody.answer(&wait),
        super::ReplySubmissionKind::Handover(super::ReplyHandoverKind::HandedToConnection)
    );
    let reply = reader.replies.try_recv().unwrap();
    assert_eq!(reply.id, json!(41));
    assert_eq!(reply.result, Ok(json!({"decision":"accept"})));
}

/// A prompt whose turn Codex has accepted, and Codex's end of its socket.
async fn accepted_prompt(
    ctx: &DrainContext,
    catalog: &mut AcpSchemaCatalog,
) -> (crate::PendingAcpPrompt, Wire) {
    let (session, mut wire) = resume(ctx, None, None).await;
    let mut session = session.unwrap();
    session.approvals = Some(ctx.approvals.clone());
    let params = json!({"sessionId":THREAD,"prompt":[{"type":"text","text":"fixture"}]});
    let (prompt, ()) = tokio::join!(
        crate::PendingAcpPrompt::start(session, catalog, json!("p"), &params),
        async {
            let request = read(&mut wire).await;
            assert_eq!(request["method"], "thread/read");
            send(&mut wire,json!({"id":request["id"],"result":{"thread":{"id":THREAD,"status":{"type":"idle"}}}})).await;
            let request = read(&mut wire).await;
            assert_eq!(request["method"], "turn/start");
            send(
                &mut wire,
                json!({"id":request["id"],"result":{"turn":{"id":TURN}}}),
            )
            .await;
        }
    );
    (prompt.unwrap(), wire)
}

/// The socket breaks at the refusal of an open request, or at the interrupt when none is open.
/// Codex hears of no stop, so what it asks is answered by the next load.
#[tokio::test]
async fn a_stop_that_meets_a_broken_socket_leaves_the_turn_for_the_next_load() {
    for asked in [true, false] {
        let ctx = context();
        let mut peer = crate::test_support::native_approval_peer::NativeApprovalPeer::attach(
            &ctx.approvals,
            Arc::new(router_clock::ManualClock::new(
                "2030-01-01T10:00:00Z".parse().unwrap(),
            )),
        );
        let mut catalog = AcpSchemaCatalog::load().unwrap();
        let (mut prompt, mut first) = accepted_prompt(&ctx, &mut catalog).await;
        let mut ask = None;
        if asked {
            send(&mut first, command(json!(1))).await;
            assert!(prompt.next_event(&mut catalog).await.unwrap().is_none());
            ask = peer.asks.recv().await;
        }
        drop(first);

        let stopped = prompt.cancel().await.unwrap();

        assert_eq!(
            stopped["result"]["_meta"]["codex-router/nativeInterruption"]["state"],
            "unknown"
        );
        let ended = ask.map(|ask| {
            (
                ask.waiting_request().clone(),
                switchboard_approval_ports::MacWaitCause::TurnStopRequested,
            )
        });
        assert_eq!(peer.ends.try_recv().ok(), ended);
        drop(prompt);
        let mut replacement = load(&ctx, Some(TURN)).await;
        send(&mut replacement, command(json!(1))).await;
        assert_eq!(
            read(&mut replacement).await,
            json!({"id":1,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
        );
        complete(&ctx, &mut replacement).await;
    }
}

#[tokio::test]
async fn losing_an_accepted_prompt_socket_marks_only_its_own_turn_for_recovery() {
    let ctx = context();
    let mut catalog = AcpSchemaCatalog::load().unwrap();
    let (mut prompt, first) = accepted_prompt(&ctx, &mut catalog).await;
    drop(first);
    assert!(matches!(
        prompt.next_event(&mut catalog).await.unwrap(),
        Some(crate::PromptEvent::Terminal(_))
    ));
    drop(prompt);
    closed_without_reply(&mut load(&ctx, Some(OTHER)).await).await;
    assert!(ctx.tasks.is_empty());
    let mut replacement = load(&ctx, Some(TURN)).await;
    let mut unrelated = command(json!(1));
    unrelated["params"]["turnId"] = json!(OTHER);
    send(&mut replacement, unrelated).await;
    send(&mut replacement, command(json!(2))).await;
    assert_eq!(
        read(&mut replacement).await,
        json!({"id":2,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
    );
    complete(&ctx, &mut replacement).await;
}

#[tokio::test]
async fn one_or_two_replayed_requests_get_errors_and_a_later_load_succeeds() {
    for count in [1, 2] {
        let ctx = context();
        orphan(&ctx);
        let mut wire = load(&ctx, Some(TURN)).await;
        let ids = [json!(7), json!("7")];
        for id in ids.iter().take(count) {
            send(&mut wire, command(id.clone())).await;
        }
        for id in ids.iter().take(count) {
            assert_eq!(
                read(&mut wire).await,
                json!({"id":id,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
            );
        }
        complete(&ctx, &mut wire).await;
        drop(load(&ctx, None).await);
    }
}

#[tokio::test]
async fn an_external_answer_does_not_stop_the_drain_from_handling_later_requests() {
    let ctx = context();
    orphan(&ctx);
    let mut wire = load(&ctx, Some(TURN)).await;
    send(&mut wire, command(json!(1))).await;
    send(
        &mut wire,
        json!({"method":"serverRequest/resolved","params":{"threadId":THREAD,"requestId":1}}),
    )
    .await;
    // The app-server took another client's answer first and ignores this one.
    assert_eq!(
        read(&mut wire).await,
        json!({"id":1,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
    );
    send(&mut wire,json!({"id":2,"method":"item/permissions/requestApproval","params":{"threadId":THREAD,"turnId":TURN,"permissions":{}}})).await;
    assert_eq!(
        read(&mut wire).await,
        json!({"id":2,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
    );
    complete(&ctx, &mut wire).await;
}

#[tokio::test]
async fn orphan_answers_a_dynamic_call_and_turnless_forms_but_never_another_turn() {
    use std::io::Seek as _;
    let output = Arc::new(tempfile::tempfile().unwrap());
    let subscriber = tracing_subscriber::fmt()
        .json()
        .without_time()
        .with_max_level(tracing::Level::WARN)
        .with_writer(output.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let ctx = context();
    orphan(&ctx);
    let mut wire = load(&ctx, Some(TURN)).await;
    let dynamic = json!({"method":"item/tool/call","id":42,"params":{
        "threadId":THREAD,"turnId":TURN,"callId":"tool","tool":"dynamic","arguments":{}
    }});
    let mut other = dynamic.clone();
    other["id"] = json!(40);
    other["params"]["turnId"] = json!(OTHER);
    send(&mut wire, other).await;
    let mut other_thread = dynamic.clone();
    other_thread["id"] = json!(41);
    other_thread["params"]["threadId"] = json!(OTHER);
    send(&mut wire, other_thread).await;
    let form = json!({"method":"mcpServer/elicitation/request","id":"form","params":{
        "threadId":THREAD,"serverName":"external","mode":"form","message":"Choose",
        "requestedSchema":{"type":"object","properties":{"note":{"type":"string"}}}
    }});
    let mut null_turn = form.clone();
    null_turn["id"] = json!("null-turn");
    null_turn["params"]["turnId"] = Value::Null;
    for request in [dynamic, form, null_turn] {
        let id = request["id"].clone();
        send(&mut wire, request).await;
        assert_eq!(
            read(&mut wire).await,
            json!({"id":id,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
        );
    }
    complete(&ctx, &mut wire).await;
    let mut reader = output.as_ref();
    reader.rewind().unwrap();
    let log = std::io::read_to_string(reader).unwrap();
    let warnings: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(warnings.len(), 3);
    for (event, (method, turn, id)) in warnings.iter().zip([
        ("item/tool/call", TURN, json!(42)),
        ("mcpServer/elicitation/request", "none", json!("form")),
        ("mcpServer/elicitation/request", "none", json!("null-turn")),
    ]) {
        assert_eq!(event["level"], "WARN");
        let fields = &event["fields"];
        assert_eq!(fields["method"], method);
        assert_eq!(fields["thread_id"], THREAD);
        assert_eq!(fields["turn_id"], turn);
        assert_eq!(fields["request_id"], id.to_string());
        assert_eq!(fields["reason"], "The original Codex connection was lost");
        assert_eq!(fields["interrupt_turn"], false);
    }
    assert!(!log.contains("Choose"));
}

#[tokio::test]
async fn two_loads_leave_one_drain_and_a_lost_drain_can_be_replaced() {
    let ctx = context();
    orphan(&ctx);
    let (mut a, mut b) = tokio::join!(load(&ctx, Some(TURN)), load(&ctx, Some(TURN)));
    assert_eq!(ctx.tasks.len(), 1);
    let mut winner = tokio::select! {
        ()=closed_without_reply(&mut a)=>b,
        ()=closed_without_reply(&mut b)=>a
    };
    send(&mut winner, command(json!(3))).await;
    assert_eq!(
        read(&mut winner).await,
        json!({"id":3,"error":{"code":-32000,"message":"The original Codex connection was lost"}})
    );
    drop(winner);
    ctx.tasks.close();
    ctx.tasks.wait().await;
    ctx.tasks.reopen();
    let mut replacement = load(&ctx, Some(TURN)).await;
    assert_eq!(ctx.tasks.len(), 1);
    ctx.retired.cancel();
    ctx.tasks.close();
    ctx.tasks.wait().await;
    closed_without_reply(&mut replacement).await;
}
