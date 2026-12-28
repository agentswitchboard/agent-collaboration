use super::test_support::{BUSY, Reports, failed};
use super::*;
use StartFailureReason::{SessionBlocked, SessionBusy, SessionGone};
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
    json!({"method":"item/commandExecution/requestApproval","id":0,"params":{"threadId":THREAD,"turnId":TURN}})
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

    async fn cancelled(&mut self) {
        assert_eq!(
            self.receive().await,
            json!({"id":0,"result":{"decision":"cancel"}})
        );
        let interrupt = self.request("turn/interrupt").await;
        assert_eq!(
            interrupt["params"],
            json!({"threadId":THREAD,"turnId":TURN})
        );
        self.reply(&interrupt, json!({})).await;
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

struct ScheduledAccess(
    std::sync::Mutex<Result<(), collaboration_protocol::ConversationOperationFailureKind>>,
);

impl codex_acp_adapter::CodexSessionAccess for ScheduledAccess {
    fn refuse_unproven(
        &self,
        _: collaboration_protocol::OperationId,
    ) -> collaboration_protocol::ConversationOperationFailure {
        panic!("a scheduled prompt must not create a session")
    }
    fn require_open<'a>(
        &'a self,
        session: &'a str,
    ) -> BoxFuture<'a, Result<(), collaboration_protocol::ConversationOperationFailureKind>> {
        assert_eq!(session, THREAD);
        Box::pin(std::future::ready(*self.0.lock().unwrap()))
    }
    fn restore<'a>(&'a self, session: &'a str) -> BoxFuture<'a, std::io::Result<()>> {
        assert_eq!(session, THREAD);
        assert!(
            self.0.lock().unwrap().is_ok(),
            "a closed session must not restore a bearer"
        );
        Box::pin(std::future::ready(Ok(())))
    }
    fn thread_servers<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, std::io::Result<Option<codex_acp_adapter::RouterThreadServers>>> {
        Box::pin(std::future::ready(Ok(None)))
    }
}

/// A thread of the Router, whose tool servers Codex has to be given.
#[derive(Default)]
struct RouterThread {
    /// Why the servers cannot be given.
    failure: Option<std::io::ErrorKind>,
    /// Closed as soon as the servers were asked for.
    closes: bool,
    asked: std::sync::atomic::AtomicBool,
}
impl codex_acp_adapter::CodexSessionAccess for RouterThread {
    fn refuse_unproven(
        &self,
        _: collaboration_protocol::OperationId,
    ) -> collaboration_protocol::ConversationOperationFailure {
        panic!("a scheduled prompt must not create a session")
    }
    fn require_open<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), collaboration_protocol::ConversationOperationFailureKind>> {
        let closed = self.closes && self.asked.load(std::sync::atomic::Ordering::SeqCst);
        Box::pin(std::future::ready(if closed {
            Err(collaboration_protocol::ConversationOperationFailureKind::SessionClosed)
        } else {
            Ok(())
        }))
    }
    fn restore<'a>(&'a self, _: &'a str) -> BoxFuture<'a, std::io::Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn thread_servers<'a>(
        &'a self,
        session: &'a str,
    ) -> BoxFuture<'a, std::io::Result<Option<codex_acp_adapter::RouterThreadServers>>> {
        assert_eq!(session, THREAD);
        self.asked.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(failure) = self.failure {
            return Box::pin(std::future::ready(Err(failure.into())));
        }
        let settings = json!({"agent-router-session": {"enabled": false}});
        Box::pin(std::future::ready(Ok(Some(
            codex_acp_adapter::RouterThreadServers {
                servers: vec![json!({
                    "name": "router-session", "command": "/bin/bridge", "args": ["file"], "env": [],
                })],
                settings: settings.as_object().unwrap().clone(),
            },
        ))))
    }
}

/// A schedule can be the first to load a thread after Codex started again, and Codex remembers
/// no servers.
#[tokio::test]
async fn a_schedule_that_loads_a_thread_of_the_router_gives_it_its_tool_servers() {
    let mut fixture = Fixture::new();
    Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
        UnmaterializedThreadHolder::with_managed_access(Arc::new(RouterThread::default())),
    );
    let task = fixture.spawn();
    let mut server = fixture.server().await;
    let read = server.read().await;
    server.reply(&read, thread("notLoaded")).await;

    let resume = server.request("thread/resume").await;

    assert_eq!(
        resume["params"],
        json!({"threadId": THREAD, "config": {"mcp_servers": {
            "router-session": {"command": "/bin/bridge", "args": ["file"], "env": {}},
            "agent-router-session": {"enabled": false},
        }}})
    );
    server.reply(&resume, thread("idle")).await;
    server.accept_turn(&fixture.reports).await;
    server.send(completion("completed")).await;
    fixture.terminal(task, Outcome::TurnFinished {}).await;
}

/// "Busy" says that a later try can succeed, so it is not said of a Host without the bridge or
/// of a session that has been closed.
#[tokio::test]
async fn a_schedule_whose_thread_cannot_have_its_tools_says_whether_waiting_helps() {
    use std::io::ErrorKind;
    for (failure, closes, expected) in [
        (ErrorKind::Unsupported, false, SessionBlocked),
        (ErrorKind::Other, true, SessionBlocked),
        (ErrorKind::Other, false, SessionBusy),
    ] {
        let mut fixture = Fixture::new();
        Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
            UnmaterializedThreadHolder::with_managed_access(Arc::new(RouterThread {
                failure: Some(failure),
                closes,
                ..RouterThread::default()
            })),
        );
        let task = fixture.spawn();
        let mut server = fixture.server().await;
        let read = server.read().await;
        server.reply(&read, thread("notLoaded")).await;

        assert!(
            !matches!(server.0.next().await, Some(Ok(Message::Text(_)))),
            "Codex loads the thread without its tools"
        );
        fixture
            .check(task, 0, &[Outcome::StartFailed { reason: expected }])
            .await;
    }
}

/// Codex refuses a thread whose required servers do not start. The session is still there, so
/// "gone" would be false.
#[tokio::test]
async fn a_schedule_whose_threads_tools_do_not_start_is_blocked_and_not_gone() {
    let mut fixture = Fixture::new();
    Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
        UnmaterializedThreadHolder::with_managed_access(Arc::new(RouterThread::default())),
    );
    let task = fixture.spawn();
    let mut server = fixture.server().await;
    let read = server.read().await;
    server.reply(&read, thread("notLoaded")).await;
    let resume = server.request("thread/resume").await;

    let words = "error resuming thread: required MCP servers failed to initialize: router-session: timed out";
    server.reject(&resume, words).await;

    let blocked = Outcome::StartFailed {
        reason: SessionBlocked,
    };
    fixture.check(task, 0, &[blocked]).await;
}

#[tokio::test]
async fn a_saved_closure_blocks_before_native_connect_and_again_before_turn_start() {
    use collaboration_protocol::ConversationOperationFailureKind as Kind;
    let mut fixture = Fixture::new();
    let access = Arc::new(ScheduledAccess(Mutex::new(Ok(()))));
    Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
        UnmaterializedThreadHolder::with_managed_access(access.clone()),
    );
    let blocked = Outcome::StartFailed {
        reason: SessionBlocked,
    };
    for reason in [Kind::SessionClosed, Kind::SessionArchived] {
        *access.0.lock().unwrap() = Err(reason);
        let reports = Reports::default();
        let run = fixture.runner.try_execute(THREAD, TEXT, &reports);
        tokio::select! {
            result=run => assert_eq!(result,ScheduledPromptTierOutcome::Handled),
            _=fixture.listener.accept()=>panic!("a closed schedule opened the native connection"),
        }
        reports.check(0, std::slice::from_ref(&blocked));
    }
    *access.0.lock().unwrap() = Ok(());
    let task = fixture.spawn();
    let mut server = fixture.server().await;
    let resume = server.resume("idle").await;
    *access.0.lock().unwrap() = Err(Kind::SessionClosed);
    server.reply(&resume, thread("idle")).await;
    assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
    fixture.check(task, 0, &[blocked]).await;
}

#[tokio::test]
async fn a_close_while_reading_a_sleeping_thread_prevents_resume() {
    let mut fixture = Fixture::new();
    let access = Arc::new(ScheduledAccess(Mutex::new(Ok(()))));
    Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
        UnmaterializedThreadHolder::with_managed_access(access.clone()),
    );
    let task = fixture.spawn();
    let mut server = fixture.server().await;
    let read = server.read().await;
    *access.0.lock().unwrap() =
        Err(collaboration_protocol::ConversationOperationFailureKind::SessionClosed);
    server.reply(&read, thread("notLoaded")).await;
    assert!(
        !matches!(server.0.next().await, Some(Ok(Message::Text(_)))),
        "the closed thread received a resume"
    );
    fixture
        .check(
            task,
            0,
            &[Outcome::StartFailed {
                reason: SessionBlocked,
            }],
        )
        .await;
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
async fn loaded_client_resolves_in_grace_without_router_writes_or_stale_interrupts() {
    let f = Fixture::new();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let deadline = ClockInstant::ZERO.after(Duration::from_secs(60));
    tokio::select! {
        () = f.clock.not_due_check_now(deadline) => {}
        msg = server.receive() => panic!("unexpected response during grace {msg}"),
    }
    f.clock.advance(Duration::from_secs(59)).unwrap();
    f.clock.not_due_check_now(deadline).await;
    let wait = f.clock.active_waits()[0];
    server.send(resolution()).await;
    f.clock.wait_until_dropped(wait.id).await;
    assert!(f.clock.active_waits().is_empty());
    f.clock.advance(Duration::from_secs(1)).unwrap();
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::TurnFinished {}).await;
    assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
}

#[tokio::test]
async fn socket_resolution_ready_at_grace_expiry_wins_without_cancel_or_interrupt() {
    use std::task::{Context, Wake, Waker};
    struct Readable(tokio::sync::Notify);
    impl Wake for Readable {
        fn wake(self: Arc<Self>) {
            self.0.notify_one();
        }
    }
    let f = Fixture::new();
    let mut run = f.runner.try_execute(THREAD, TEXT, f.reports.as_ref());
    let mut server = tokio::select! {
        _ = &mut run => panic!("ended before approval"),
        server = async {
            let mut server = f.server().await;
            let resume = server.resume("idle").await;
            server.reply(&resume,thread("idle")).await;
            server.accept_turn(&f.reports).await;
            server.send(approval()).await;
            f.clock.not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(60))).await;
            server
        } => server
    };
    // Observe the socket wake without letting the runner consume it until the timer is due.
    let ready = Arc::new(Readable(tokio::sync::Notify::new()));
    let waker = Waker::from(ready.clone());
    assert!(
        run.as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    server.send(resolution()).await;
    ready.0.notified().await;
    f.clock.advance(Duration::from_secs(60)).unwrap();
    assert!(futures_util::poll!(&mut run).is_pending());
    assert!(
        f.clock.active_waits().is_empty(),
        "resolution must clear grace before refusal"
    );
    server.send(completion("completed")).await;
    assert_eq!(run.await, ScheduledPromptTierOutcome::Handled);
    f.reports.check(1, &[accepted(), Outcome::TurnFinished {}]);
    assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
}

#[tokio::test]
async fn unanswered_loaded_request_expires_at_sixty_seconds() {
    let f = Fixture::new();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let mut wrong = resolution();
    wrong["params"]["threadId"] = json!(OTHER);
    server.send(wrong).await;
    let deadline = ClockInstant::ZERO.after(Duration::from_secs(60));
    f.clock.not_due_check_now(deadline).await;
    f.clock.advance(Duration::from_secs(59)).unwrap();
    f.clock.not_due_check_now(deadline).await;
    assert!(server.0.next().now_or_never().is_none());
    f.clock.advance(Duration::from_secs(1)).unwrap();
    server.cancelled().await;
    f.terminal(
        task,
        failed("The scheduled turn needed an approval that went unanswered."),
    )
    .await;
}

#[tokio::test]
async fn router_opened_refuses_immediately_and_interrupts_only_its_turn() {
    for status in ["missing", "notLoaded"] {
        let f = Fixture::new();
        let (task, mut server) = f.started(status).await;
        let mut unrelated = approval();
        unrelated["params"]["turnId"] = json!(OTHER);
        unrelated["id"] = json!(1);
        server.send(unrelated).await;
        server.send(approval()).await;
        tokio::select! {
            () = f.clock.not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(60))) => panic!("unexpected grace"),
            () = server.cancelled() => {}
        }
        f.terminal(task,failed("The scheduled turn needed an approval that this build cannot answer without an attached Codex client.")).await;
    }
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
