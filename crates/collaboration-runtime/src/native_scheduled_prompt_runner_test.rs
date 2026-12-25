use super::test_support::{BUSY, Reports, failed};
use super::*;
use StartFailureReason::{SessionBlocked, SessionBusy, SessionGone};
use codex_acp_adapter::test_support::native_approval_peer::NativeApprovalPeer;
use codex_acp_adapter::{
    AcpSchemaCatalog, AcpSessionBinding, SessionSetupInputs,
    test_support::conversation_operation_recorder::AcceptingConversationRecorder,
};
use codex_native_integration::NativeSchemaBundle;
use futures_util::{FutureExt, SinkExt, StreamExt};
use router_clock::ManualClock;
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

#[path = "scheduled_file_approval_test.rs"]
mod file_approval;
#[path = "scheduled_refusal_warning_test.rs"]
mod refusal_warning;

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

struct Fixture {
    root: tempfile::TempDir,
    listener: UnixListener,
    runner: Arc<NativeScheduledPromptRunner>,
    clock: Arc<ManualClock>,
    reports: Arc<Reports>,
}

struct Server(WebSocketStream<UnixStream>);

fn accepted() -> Outcome {
    let accepted_at = "2030-01-01T10:00:00Z".parse().unwrap();
    Outcome::TurnAccepted { accepted_at }
}

fn thread(status: &str) -> Value {
    json!({"thread":{"id":THREAD,"status":{"type":status},"turns":[]}})
}

fn completion(status: &str) -> Value {
    json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":status}}})
}

fn approval() -> Value {
    json!({"method":"item/commandExecution/requestApproval","id":0,"params":{"threadId":THREAD,"turnId":TURN,"itemId":"cmd","command":"echo ok","availableDecisions":["accept","cancel"]}})
}

fn resolution() -> Value {
    json!({"method":"serverRequest/resolved","id":null,"params":{"threadId":THREAD,"requestId":0}})
}

impl Server {
    async fn receive(&mut self) -> Value {
        let frame = self.0.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    async fn send(&mut self, message: Value) {
        let frame = Message::text(message.to_string());
        self.0.send(frame).await.unwrap();
    }

    async fn request(&mut self, method: &str) -> Value {
        let request = self.receive().await;
        assert_eq!(request["method"], method);
        request
    }

    async fn reply(&mut self, request: &Value, result: Value) {
        self.send(json!({"id":request["id"],"result":result})).await;
    }

    async fn reject(&mut self, request: &Value, message: &str) {
        self.send(json!({"id":request["id"],"error":{"code":-32600,"message":message}}))
            .await;
    }

    async fn read(&mut self) -> Value {
        let read = self.request("thread/read").await;
        let params = json!({"threadId":THREAD,"includeTurns":false});
        assert_eq!(read["params"], params);
        read
    }

    async fn resume(&mut self, status: &str) -> Value {
        let read = self.read().await;
        if status == "missing" {
            self.reject(&read, &format!("thread not loaded: {THREAD}"))
                .await;
        } else {
            self.reply(&read, thread(status)).await;
        }
        let resume = self.request("thread/resume").await;
        assert_eq!(resume["params"], json!({"threadId":THREAD}));
        resume
    }

    async fn accept_turn(&mut self, reports: &Reports) {
        let start = self.request("turn/start").await;
        reports.check(1, &[]);
        let params = &start["params"];
        assert_eq!(params["threadId"], THREAD);
        assert_eq!(params["input"], json!([{"type":"text","text":TEXT}]));
        let id = params["clientUserMessageId"].as_str().unwrap();
        assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 7);
        self.reply(&start, json!({"turn":{"id":TURN}})).await;
    }

    async fn unanswered(&mut self, message: &str) {
        assert_eq!(
            self.receive().await,
            json!({"id":0,"error":{"code":-32000,"message":message}})
        );
    }
}

type Task = tokio::task::JoinHandle<ScheduledPromptTierOutcome>;

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("n");
        let listener = UnixListener::bind(&path).unwrap();
        let backend = test_support::backend(root.path().to_owned(), path, schemas());
        let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
        let runner = NativeScheduledPromptRunner::new(backend, Arc::default(), clock.clone());
        let runner = Arc::new(runner);
        Self {
            root,
            listener,
            runner,
            clock,
            reports: Arc::default(),
        }
    }

    fn approvals(&self) -> NativeApprovalPeer {
        NativeApprovalPeer::attach(self.runner.holder.approvals(), self.clock.clone())
    }

    fn spawn(&self) -> Task {
        let runner = self.runner.clone();
        let reports = self.reports.clone();
        tokio::spawn(async move { runner.try_execute(THREAD, TEXT, reports.as_ref()).await })
    }

    async fn server(&self) -> Server {
        let (stream, _) = self.listener.accept().await.unwrap();
        let mut server = Server(tokio_tungstenite::accept_async(stream).await.unwrap());
        let init = server.request("initialize").await;
        server.reply(&init, json!({})).await;
        server.request("initialized").await;
        server
    }

    async fn ready(&self, status: &str) -> (Task, Server) {
        let task = self.spawn();
        let mut server = self.server().await;
        let resume = server.resume(status).await;
        server.reply(&resume, thread("idle")).await;
        (task, server)
    }

    async fn started(&self, status: &str) -> (Task, Server) {
        let (task, mut server) = self.ready(status).await;
        server.accept_turn(&self.reports).await;
        (task, server)
    }

    async fn check(&self, task: Task, marks: usize, expected: &[Outcome]) {
        assert_eq!(task.await.unwrap(), ScheduledPromptTierOutcome::Handled);
        self.reports.check(marks, expected);
        assert!(self.runner.active_threads.lock().unwrap().is_empty());
    }

    async fn terminal(&self, task: Task, outcome: Outcome) {
        self.check(task, 1, &[accepted(), outcome]).await;
    }

    async fn held(&self) -> Server {
        let scope = format!("session-{OTHER}");
        let scratch = self.root.path().join("scratch").join(&scope);
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).unwrap();
        let admission = self.runner.backend.gate.acquire().unwrap();
        let (connection, mut server) =
            tokio::join!(Connection::connect(admission.backend_path()), self.server());
        let actor = json!({"endpoint":self.runner.backend.endpoint,"sessionId":OTHER});
        let cwd = self.root.path();
        let inputs = SessionSetupInputs {
            connection: connection.unwrap(),
            schemas: admission.schemas().unwrap(),
            generation: admission.generation().clone(),
            params: json!({"cwd":cwd,"mcpServers":[],"_meta":{"codexRouter":{
                "model":"fixture","effort":"medium","access":"workspace-write","createdBy":actor,"approver":actor,
                "scratchScope":scope,"scratchPath":scratch
            }}}),
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            scratch_scopes: Arc::new(crate::OpenScratchScopes::new()),
        };
        let mut catalog = AcpSchemaCatalog::load().unwrap();
        let (binding, ()) = tokio::join!(AcpSessionBinding::create(&mut catalog, inputs), async {
            let request = server.request("thread/start").await;
            server
                .reply(
                    &request,
                    json!({"model":"fixture","cwd":cwd,"thread":{"id":THREAD,"cwd":cwd}}),
                )
                .await;
        });
        self.runner.holder.hold(binding.unwrap());
        server
    }
}

#[tokio::test]
async fn invalid_inputs_are_refused_before_admission() {
    let f = Fixture::new();
    f.runner.backend.gate.retire().unwrap();
    for (id, text, reason) in [
        ("invalid", TEXT, SessionGone),
        (THREAD, "", SessionBlocked),
        (THREAD, TEXT, SessionBusy),
    ] {
        let reports = Reports::default();
        f.runner.try_execute(id, text, &reports).await;
        reports.check(0, &[Outcome::StartFailed { reason }]);
    }
}

#[tokio::test]
async fn read_and_resume_refuse_busy_missing_or_invalid_threads_before_submission() {
    for case in 0..10 {
        let f = Fixture::new();
        let task = f.spawn();
        let mut server = f.server().await;
        if case < 3 {
            let read = server.read().await;
            match case {
                0 => server.reply(&read, thread("active")).await,
                1 => {
                    server
                        .reject(&read, &format!("thread not loaded: {OTHER}"))
                        .await
                }
                _ => {
                    server
                        .reply(
                            &read,
                            json!({"thread":{"id":OTHER,"status":{"type":"idle"}}}),
                        )
                        .await
                }
            }
        } else {
            let resume = server.resume("idle").await;
            match case {
                3 => server.reply(&resume,thread("active")).await,
                4 => server.reply(&resume,thread("notLoaded")).await,
                5 => server.reject(&resume,"unrelated").await,
                6 => server.reply(&resume,json!({"thread":{"id":THREAD,"status":{"type":"idle"},"turns":[{"status":"inProgress"}]}})).await,
                7 => server.reply(&resume,json!({})).await,
                8 => f.runner.backend.gate.retire().unwrap(),
                _ => f.clock.advance(Duration::from_secs(30)).unwrap(),
            }
        }
        assert!(
            !matches!(server.0.next().await, Some(Ok(Message::Text(_)))),
            "unexpected dispatch in case {case}"
        );
        let reason = if matches!(case, 1 | 4 | 5) {
            SessionGone
        } else {
            SessionBusy
        };
        f.check(task, 0, &[Outcome::StartFailed { reason }]).await;
    }
}

#[tokio::test]
async fn rejection_reads_again_and_never_infers_missing_from_provider_text() {
    for (status, reason) in [
        ("idle", SessionBusy),
        ("active", SessionBusy),
        ("notLoaded", SessionGone),
        ("missing", SessionGone),
    ] {
        let f = Fixture::new();
        let (task, mut server) = f.ready("idle").await;
        let start = server.request("turn/start").await;
        server.reject(&start, "thread not found").await;
        let read = server.read().await;
        if status == "missing" {
            server.reject(&read, "gone").await;
        } else {
            server.reply(&read, thread(status)).await;
        }
        f.check(task, 1, &[Outcome::StartFailed { reason }]).await;
    }
}

#[tokio::test]
async fn ambiguous_start_never_reports_a_retryable_failure() {
    for case in 0..4 {
        let f = Fixture::new();
        let (task, mut server) = f.ready("idle").await;
        let start = server.request("turn/start").await;
        f.reports.check(1, &[]);
        match case {
            0 => drop(server),
            1 => server.reply(&start, json!({"turn":{}})).await,
            2 => f.clock.advance(Duration::from_secs(30)).unwrap(),
            _ => f.runner.backend.gate.retire().unwrap(),
        }
        f.check(task, 1, &[]).await;
    }
}

#[tokio::test]
async fn concurrent_schedule_is_busy_until_the_observer_drops() {
    let f = Fixture::new();
    let (task, _server) = f.started("idle").await;
    f.reports.accepted.notified().await;
    let second = Reports::default();
    assert_eq!(
        f.runner.try_execute(THREAD, TEXT, &second).now_or_never(),
        Some(ScheduledPromptTierOutcome::Handled)
    );
    second.check(0, &[BUSY]);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    f.reports.check(1, &[accepted()]);
    assert!(ScheduledThreadLease::try_acquire(&f.runner.active_threads, THREAD).is_ok());
}

#[tokio::test]
async fn only_valid_matching_completed_turn_finishes_even_with_null_notification_id() {
    let statuses = [
        "completed",
        "interrupted",
        "failed",
        "unknown",
        "invalid",
        "closed",
        "retired",
    ];
    for status in statuses {
        let f = Fixture::new();
        let (task, mut server) = f.started("idle").await;
        let mut wrong = completion("failed");
        wrong["params"]["turn"]["id"] = json!(OTHER);
        server.send(wrong).await;
        server.send(json!({"method":"turn/completed","params":{"threadId":OTHER,"turn":{"id":TURN,"status":"failed"}}})).await;
        let expected = match status {
            "invalid" => {
                server.send(json!({"params":{}})).await;
                drop(server);
                failed(
                    "The native Codex session sent an unexpected message before the scheduled turn completed.",
                )
            }
            "closed" | "retired" => {
                if status == "retired" {
                    f.reports.accepted.notified().await;
                    f.runner.backend.gate.retire().unwrap();
                } else {
                    drop(server);
                }
                failed("The native Codex session ended before the scheduled turn completed.")
            }
            _ => {
                let mut done = completion(status);
                done["id"] = Value::Null;
                server.send(done).await;
                if status == "completed" {
                    Outcome::TurnFinished {}
                } else {
                    failed("The scheduled turn stopped before completing.")
                }
            }
        };
        f.terminal(task, expected).await;
    }
}

#[tokio::test]
async fn loaded_client_resolution_withdraws_the_wait_without_a_late_reply() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let ask = peer.asks.recv().await.unwrap();
    server.send(resolution()).await;
    let (ended, _) = peer.ends.recv().await.unwrap();
    assert_eq!(&ended, ask.waiting_request());
    peer.decide(&ask, 1);
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
    assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
}

#[tokio::test]
async fn resolution_of_one_typed_id_never_withdraws_the_other_and_replays_do_not_duplicate() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    let mut text = approval();
    text["id"] = json!("0");
    server.send(approval()).await;
    server.send(approval()).await;
    server.send(text).await;
    let first = peer.asks.recv().await.unwrap();
    let second = peer.asks.recv().await.unwrap();
    server.send(resolution()).await;
    assert_eq!(peer.ends.recv().await.unwrap().0, *first.waiting_request());
    assert!(peer.asks.try_recv().is_err());
    peer.decide(&second, 2);
    assert_eq!(
        server.receive().await,
        json!({"id":"0","result":{"decision":"decline"}})
    );
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
}

#[tokio::test]
async fn loaded_wait_survives_the_old_grace_deadline_until_custody_expires_it() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let ask = peer.asks.recv().await.unwrap();
    let mut unrelated = resolution();
    unrelated["params"]["threadId"] = json!(OTHER);
    server.send(unrelated).await;
    for seconds in [59, 1] {
        f.clock.advance(Duration::from_secs(seconds)).unwrap();
        assert!(server.0.next().now_or_never().is_none());
        assert!(f.clock.active_waits().is_empty());
    }
    peer.expire(&ask);
    server.unanswered("Approval request timed out").await;
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
}

#[tokio::test]
async fn router_opened_prompts_only_answer_their_own_turn_and_continue() {
    for status in ["missing", "notLoaded", "idle"] {
        let f = Fixture::new();
        let mut peer = f.approvals();
        let (task, mut server) = f.started(status).await;
        let mut unrelated = approval();
        unrelated["params"]["turnId"] = json!(OTHER);
        unrelated["id"] = json!(1);
        server.send(unrelated).await;
        server.send(approval()).await;
        let ask = peer.asks.recv().await.unwrap();
        assert!(f.clock.active_waits().is_empty());
        peer.decide(&ask, 1);
        assert_eq!(
            server.receive().await,
            json!({"id":0,"result":{"decision":"accept"}})
        );
        server.send(completion("completed")).await;
        f.terminal(task, Outcome::TurnFinished {}).await;
    }
}

#[tokio::test]
async fn scheduled_observer_does_not_answer_the_original_prompt_owners_request() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let registry = f.runner.holder.approvals();
    let generation = f
        .runner
        .backend
        .gate
        .acquire()
        .unwrap()
        .generation()
        .clone();
    let mut owner = registry.accept_turn(&generation, THREAD, TURN).unwrap();
    assert!(owner.handle_callback(&approval()).is_none());
    let ask = peer.asks.recv().await.unwrap();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let mut changed = approval();
    changed["params"]["command"] = json!("different");
    server.send(changed).await;
    server.unanswered("Codex request content changed").await;
    assert!(peer.asks.try_recv().is_err());
    peer.decide(&ask, 1);
    let reply = owner.try_reply().unwrap();
    assert_eq!(reply.id, json!(0));
    assert_eq!(reply.result, Ok(json!({"decision":"accept"})));
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
}

#[tokio::test]
async fn held_unavailable_connection_is_finished_and_healthy_rejection_restored() {
    let cases = ["dead", "reusable", "read lost", "aborted", "stale"];
    for case in cases {
        let healthy = case == "reusable";
        let f = Fixture::new();
        let mut server = f.held().await;
        let HeldBindingCheckout::Ready(mut binding) = f.runner.holder.checkout(THREAD) else {
            panic!("missing binding")
        };
        let busy = Reports::default();
        f.runner.try_execute(THREAD, TEXT, &busy).await;
        busy.check(0, &[BUSY]);
        if case == "dead" {
            server.0.close(None).await.unwrap();
            assert!(binding.connection_mut().next_message().await.is_err());
        }
        f.runner.holder.restore(*binding);
        if case == "stale" {
            let gate = &f.runner.backend.gate;
            let gen2 =
                serde_json::from_value(json!({"serviceEpoch":OTHER,"generation":2})).unwrap();
            gate.retire().unwrap();
            gate.activate(gen2, f.root.path().join("n"), Some(schemas()))
                .unwrap();
            f.check(f.spawn(), 0, &[BUSY]).await;
            assert!(!f.runner.holder.contains(THREAD));
            continue;
        }
        let task = f.spawn();
        if case == "aborted" {
            server.accept_turn(&f.reports).await;
            f.reports.accepted.notified().await;
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert!(!f.runner.holder.contains(THREAD));
            continue;
        }
        if case != "dead" {
            let start = server.request("turn/start").await;
            server.reject(&start, "busy").await;
            let read = server.read().await;
            if healthy {
                server.reply(&read, thread("idle")).await;
            } else {
                server.0.close(None).await.unwrap();
            }
        }
        f.check(task, 1, &[BUSY]).await;
        assert_eq!(f.runner.holder.contains(THREAD), healthy);
        if healthy {
            let retry = f.spawn();
            let start = server.request("turn/start").await;
            server.reply(&start, json!({"turn":{"id":TURN}})).await;
            server.send(completion("completed")).await;
            retry.await.unwrap();
            assert!(!f.runner.holder.contains(THREAD));
            f.reports
                .check(2, &[BUSY, accepted(), Outcome::TurnFinished {}]);
        }
    }
}
