use super::test_support::Reports;
use super::*;
use crate::helper_turn_notifier::{
    HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
    HelperTurnNoticeWrite, HelperTurnNotifier, HelperTurnOutcome, NotifierFuture,
};
use codex_acp_adapter::{
    AcpSchemaCatalog, AcpSessionBinding, CodexPromptTurnEnded, CodexPromptTurnObserver,
    CodexPromptTurnOutcome, PromptTaskInputs, SessionSetupInputs, bounded_acp_output,
    run_prompt_task_with_observer,
    test_support::conversation_operation_recorder::AcceptingConversationRecorder,
};
use codex_native_integration::NativeSchemaBundle;
use futures_util::{SinkExt, StreamExt};
use router_clock::ManualClock;
use std::collections::BTreeMap;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};
use workspace_model::SessionRef;

const THREAD: &str = "01960000-0000-7000-8000-000000000001";
const TURN: &str = "01960000-0000-7000-8000-000000000002";
const OTHER: &str = "01960000-0000-7000-8000-000000000003";
const TEXT: &str = "frozen schedule text";

fn schemas() -> Arc<NativePayloadSchemas> {
    let mut defs = serde_json::Map::new();
    for op in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        defs.insert(format!("{op}Params"), json!({"type":"object"}));
        defs.insert(format!("{op}Response"), json!({"type":"object"}));
    }
    let doc = json!({"definitions":{
        "v2": defs,
        "ServerRequest":{"type":"object","required":["method","params","id"],"properties":{"id":{"type":["integer","string"]}}},
        "ServerNotification":{"type":"object","required":["method","params"],"properties":{"method":{"type":"string"}}}
    }});
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&doc).unwrap(),
    )]))
    .unwrap();
    Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap())
}

struct Server(WebSocketStream<UnixStream>);

impl Server {
    async fn accept(listener: &UnixListener) -> Self {
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Self(tokio_tungstenite::accept_async(stream).await.unwrap());
        let init = server.request("initialize").await;
        server.reply(&init, json!({})).await;
        server.request("initialized").await;
        server
    }

    async fn receive(&mut self) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    async fn send(&mut self, message: Value) {
        self.0
            .send(Message::text(message.to_string()))
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str) -> Value {
        let request = self.receive().await;
        assert_eq!(request["method"], method);
        request
    }

    async fn reply(&mut self, request: &Value, result: Value) {
        self.send(json!({"id":request["id"],"result":result})).await;
    }

    async fn accept_scheduled_turn(&mut self) {
        let read = self.request("thread/read").await;
        self.reply(
            &read,
            json!({"thread":{"id":THREAD,"status":{"type":"notLoaded"},"turns":[]}}),
        )
        .await;
        let resume = self.request("thread/resume").await;
        self.reply(
            &resume,
            json!({"thread":{"id":THREAD,"status":{"type":"idle"},"turns":[]}}),
        )
        .await;
        let start = self.request("turn/start").await;
        self.reply(&start, json!({"turn":{"id":TURN}})).await;
    }
}

struct RecordingPorts {
    sent: Mutex<Vec<HelperTurnNoticeWrite>>,
}

impl HelperTurnNoticePorts for RecordingPorts {
    fn resolve_parent<'call>(
        &'call self,
        session_id: &'call str,
        _stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        let helper = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
            session_id: session_id.parse().unwrap(),
        };
        let parent = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
            session_id: "lead-session".parse().unwrap(),
        };
        let observe_target = collaboration_protocol::SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: "019f0000-0000-7000-8000-000000000099"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: session_id.to_owned().try_into().unwrap(),
        };
        Box::pin(async move {
            HelperParentResolution::Resolved {
                helper,
                observe_target,
                parent: HelperParentLookup::Session(parent),
            }
        })
    }

    fn helper_title<'call>(
        &'call self,
        _session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        Box::pin(async { None })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        _stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        self.sent.lock().unwrap().push(write);
        Box::pin(async { Ok(()) })
    }
}

fn expected_codex_target_json() -> String {
    serde_json::to_string(&collaboration_protocol::SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: "019f0000-0000-7000-8000-000000000099"
                .to_owned()
                .try_into()
                .unwrap(),
            endpoint_id: "codex-local".to_owned().try_into().unwrap(),
        },
        session_id: THREAD.to_owned().try_into().unwrap(),
    })
    .unwrap()
}

fn completion(status: &str) -> Value {
    json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":status}}})
}

#[tokio::test]
async fn scheduled_codex_run_reports_start_and_end_to_helper_turn_notifier() {
    let ports = Arc::new(RecordingPorts {
        sent: Mutex::new(Vec::new()),
    });
    let (notifier, task_worker) = HelperTurnNotifier::pair(ports.clone());
    let worker = tokio::spawn(task_worker.run());

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("n");
    let listener = UnixListener::bind(&path).unwrap();
    let backend = test_support::backend(root.path().to_owned(), path, schemas());
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let runner = Arc::new(
        NativeScheduledPromptRunner::new(backend, Arc::default(), clock)
            .with_helper_turn_notifier(notifier.clone()),
    );
    let reports = Arc::new(Reports::default());
    let run_runner = runner.clone();
    let run_reports = reports.clone();
    let run = tokio::spawn(async move {
        run_runner
            .try_execute(THREAD, TEXT, run_reports.as_ref())
            .await
    });
    let mut server = Server::accept(&listener).await;
    server.accept_scheduled_turn().await;
    server.send(completion("completed")).await;
    run.await.unwrap();

    notifier.stop_for_router_shutdown();
    worker.await.unwrap();

    let sent = ports.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].helper.session_id.as_str(), THREAD);
    assert_eq!(sent[0].parent.session_id.as_str(), "lead-session");
    let target = expected_codex_target_json();
    assert_eq!(
        sent[0].body.as_str(),
        format!(
            "Router notice: your helper finished its turn. \
             Ask it for its result with the next prompt, target {target}; load it first if it is not loaded."
        )
    );
    assert!(!sent[0].body.as_str().contains("events_observe"));
}

#[tokio::test]
async fn scheduled_codex_run_reports_stopped_approval_unavailable_and_clean_router_stop() {
    // 1. Interrupted scheduled turn -> "was stopped".
    // 2. Approval/question needed -> "ended its turn: it needed an answer or an approval that nobody could give".
    for (case, expected_phrase) in [
        ("stopped", "was stopped"),
        (
            "approval",
            "ended its turn: it needed an answer or an approval that nobody could give",
        ),
    ] {
        let ports = Arc::new(RecordingPorts {
            sent: Mutex::new(Vec::new()),
        });
        let (notifier, task_worker) = HelperTurnNotifier::pair(ports.clone());
        let worker = tokio::spawn(task_worker.run());
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("n");
        let listener = UnixListener::bind(&path).unwrap();
        let backend = test_support::backend(root.path().to_owned(), path, schemas());
        let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
        let runner = Arc::new(
            NativeScheduledPromptRunner::new(backend, Arc::default(), clock)
                .with_helper_turn_notifier(notifier.clone()),
        );
        let reports = Arc::new(Reports::default());
        let run_runner = runner.clone();
        let run_reports = reports.clone();
        let run = tokio::spawn(async move {
            run_runner
                .try_execute(THREAD, TEXT, run_reports.as_ref())
                .await
        });
        let mut server = Server::accept(&listener).await;
        server.accept_scheduled_turn().await;
        if case == "stopped" {
            server.send(completion("interrupted")).await;
        } else {
            server
                .send(json!({"method":"item/commandExecution/requestApproval","id":0,"params":{"threadId":THREAD,"turnId":TURN}}))
                .await;
            assert_eq!(
                server.receive().await,
                json!({"id":0,"result":{"decision":"cancel"}})
            );
            let interrupt = server.request("turn/interrupt").await;
            server.reply(&interrupt, json!({})).await;
        }
        run.await.unwrap();
        notifier.stop_for_router_shutdown();
        worker.await.unwrap();

        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "case={case}");
        let target = expected_codex_target_json();
        assert_eq!(
            sent[0].body.as_str(),
            format!(
                "Router notice: your helper {expected_phrase}. \
                 Ask it for its result with the next prompt, target {target}; load it first if it is not loaded."
            ),
            "case={case}"
        );
        assert!(!sent[0].body.as_str().contains("events_observe"));
    }

    // 3. Clean Router stop in the middle of a scheduled Codex run: stop_for_router_shutdown()
    // runs BEFORE retirement cancels the run -> once, "was cut off because the Router stopped".
    {
        let ports = Arc::new(RecordingPorts {
            sent: Mutex::new(Vec::new()),
        });
        let (notifier, task_worker) = HelperTurnNotifier::pair(ports.clone());
        let worker = tokio::spawn(task_worker.run());
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("n");
        let listener = UnixListener::bind(&path).unwrap();
        let backend = test_support::backend(root.path().to_owned(), path, schemas());
        let gate = backend.gate.clone();
        let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
        let runner = Arc::new(
            NativeScheduledPromptRunner::new(backend, Arc::default(), clock)
                .with_helper_turn_notifier(notifier.clone()),
        );
        let reports = Arc::new(Reports::default());
        let run_runner = runner.clone();
        let run_reports = reports.clone();
        let run = tokio::spawn(async move {
            run_runner
                .try_execute(THREAD, TEXT, run_reports.as_ref())
                .await
        });
        let mut server = Server::accept(&listener).await;
        server.accept_scheduled_turn().await;
        reports.accepted.notified().await;

        notifier.stop_for_router_shutdown();
        gate.retire().unwrap();
        run.await.unwrap();
        worker.await.unwrap();

        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let target = expected_codex_target_json();
        assert_eq!(
            sent[0].body.as_str(),
            format!(
                "Router notice: your helper was cut off because the Router stopped. \
                 To go on, load it if it is not loaded, and send it the next prompt, target {target}."
            )
        );
        assert!(!sent[0].body.as_str().contains("events_observe"));
    }

    // 4. Clean Router stop in the middle of an interactive Codex prompt turn:
    // stop_for_router_shutdown() runs BEFORE retired cancels the prompt task -> once,
    // "was cut off because the Router stopped" (never "its program ended").
    {
        struct BridgeObserver {
            notifier: HelperTurnNotifier,
            started: Notify,
        }
        impl CodexPromptTurnObserver for BridgeObserver {
            fn observe_turn_started(&self, session_id: String, turn_id: String) {
                self.notifier.observe_fact(HelperTurnFact::TurnStarted {
                    session_id,
                    turn_id,
                    input_id: None,
                    started_at_ms: 1_893_492_000_000,
                });
                self.started.notify_one();
            }
            fn observe_turn_ended(&self, ended: CodexPromptTurnEnded) {
                let outcome = match ended.outcome {
                    CodexPromptTurnOutcome::Turn(turn) => turn.into(),
                    CodexPromptTurnOutcome::ApprovalUnavailable => {
                        HelperTurnOutcome::ApprovalUnavailable
                    }
                };
                self.notifier.observe_fact(HelperTurnFact::TurnEnded {
                    session_id: ended.session_id,
                    turn_id: ended.turn_id,
                    outcome,
                    at_ms: 1_893_492_005_000,
                });
            }
        }

        let ports = Arc::new(RecordingPorts {
            sent: Mutex::new(Vec::new()),
        });
        let (notifier, task_worker) = HelperTurnNotifier::pair(ports.clone());
        let worker = tokio::spawn(task_worker.run());
        let observer = Arc::new(BridgeObserver {
            notifier: notifier.clone(),
            started: Notify::new(),
        });

        let (client, server_stream) = UnixStream::pair().unwrap();
        let connection = Connection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let backend_task = tokio::spawn(async move {
            let mut socket =
                WebSocketStream::from_raw_socket(server_stream, Role::Server, None).await;
            for (method, result) in [
                (
                    "thread/resume",
                    json!({"cwd":"/work","thread":{"id":THREAD,"cwd":"/work","status":{"type":"idle"},"turns":[]}}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":THREAD,"status":{"type":"idle"},"turns":[]}}),
                ),
                ("turn/start", json!({"turn":{"id":TURN}})),
            ] {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], method);
                socket
                    .send(Message::text(
                        json!({"id":request["id"],"result":result}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
            let _ = socket.next().await;
        });
        let mut catalog = AcpSchemaCatalog::load().unwrap();
        let generation =
            serde_json::from_value(json!({"serviceEpoch":OTHER,"generation":1})).unwrap();
        let (session, _) = AcpSessionBinding::load_existing(
            &mut catalog,
            SessionSetupInputs {
                actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
                scratch_scopes: Arc::new(crate::OpenScratchScopes::new()),
                operation_id: None,
                recorder: Arc::new(AcceptingConversationRecorder),
                connection,
                schemas: schemas(),
                generation,
                params: json!({"sessionId":THREAD,"cwd":"/work","mcpServers":[]}),
            },
        )
        .await
        .unwrap();
        let (_cmd_tx, cmd_rx) = mpsc::channel(4);
        let (output, _out_rx) = bounded_acp_output(CancellationToken::new());
        let retired = CancellationToken::new();
        let prompt_task = tokio::spawn(run_prompt_task_with_observer(
            PromptTaskInputs {
                session,
                request_id: json!("prompt-stop"),
                params: json!({"sessionId":THREAD,"prompt":[{"type":"text","text":"work"}]}),
                commands: cmd_rx,
                output,
                retired: retired.clone(),
            },
            Some(Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>),
        ));
        observer.started.notified().await;

        notifier.stop_for_router_shutdown();
        retired.cancel();
        let _ = prompt_task.await.unwrap();
        worker.await.unwrap();
        backend_task.await.unwrap();

        let sent = ports.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let target = expected_codex_target_json();
        assert_eq!(
            sent[0].body.as_str(),
            format!(
                "Router notice: your helper was cut off because the Router stopped. \
                 To go on, load it if it is not loaded, and send it the next prompt, target {target}."
            )
        );
        assert!(!sent[0].body.as_str().contains("events_observe"));
    }
}
