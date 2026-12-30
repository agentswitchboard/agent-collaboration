use super::test_support::{BUSY, Reports, failed};
use super::{
    Arc, BoxFuture, Connection, Duration, HeldBindingCheckout, ManagedPromptOutcome, Mutex,
    NativePayloadSchemas, NativeScheduledPromptRunner, Outcome, ScheduledPromptTier,
    ScheduledPromptTierOutcome, ScheduledThreadLease, StartFailureReason,
    UnmaterializedBindingStore, UnmaterializedThreadHolder, Value, json, test_support,
};
use StartFailureReason::{InternalFault, SessionBlocked, SessionBusy, SessionGone};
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
        serde_json::to_vec(&doc).unwrap_or_else(|error| panic!("fixture: {error:?}")),
    )]))
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    Arc::new(
        NativePayloadSchemas::from_bundle(&bundle)
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
    )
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
    let accepted_at = "2030-01-01T10:00:00Z"
        .parse()
        .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    Outcome::TurnAccepted {
        run_session_id: None,
        accepted_at,
    }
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

type Task = tokio::task::JoinHandle<ScheduledPromptTierOutcome>;

#[path = "scheduled_prompt_fixture_io.rs"]
mod fixture_io;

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
        Box::pin(std::future::ready(
            *self
                .0
                .lock()
                .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        ))
    }
    fn restore<'a>(&'a self, session: &'a str) -> BoxFuture<'a, std::io::Result<()>> {
        assert_eq!(session, THREAD);
        assert!(
            self.0
                .lock()
                .unwrap_or_else(|error| panic!("fixture: {error:?}"))
                .is_ok(),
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
                grant: Some(codex_acp_adapter::RouterThreadGrant {
                    access: collaboration_protocol::RouterAccess::WorkspaceWrite,
                    working_directory: "/work".into(),
                    scratch_folder: "/scratch/thread".into(),
                }),
                servers: vec![json!({
                    "name": "router-session", "command": "/bin/bridge", "args": ["file"], "env": [],
                })],
                settings: settings
                    .as_object()
                    .unwrap_or_else(|| panic!("fixture missing"))
                    .clone(),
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

    assert_eq!(resume["params"]["threadId"], THREAD);
    assert_eq!(resume["params"]["permissions"], "router-workspace-write");
    let config = &resume["params"]["config"];
    assert_eq!(
        config["permissions.router-workspace-write.filesystem"]["/scratch/thread"],
        "write"
    );
    assert_eq!(
        config["shell_environment_policy.set.TMPDIR"],
        "/scratch/thread"
    );
    assert_eq!(
        config["mcp_servers"],
        json!({
            "router-session": {"command": "/bin/bridge", "args": ["file"], "env": {}},
            "agent-router-session": {"enabled": false},
        })
    );
    server.reply(&resume, thread("idle")).await;
    server.accept_turn(&fixture.reports).await;
    server.send(completion("completed")).await;
    fixture.terminal(task, Outcome::finished()).await;
}

/// "Busy" says that a later try can succeed, so it is not said of a Host without the bridge or
/// of a session that has been closed.
#[tokio::test]
async fn a_schedule_whose_thread_cannot_have_its_tools_says_whether_waiting_helps() {
    use std::io::ErrorKind;
    for (failure, closes, expected) in [
        (ErrorKind::Unsupported, false, SessionBlocked),
        (ErrorKind::Other, true, SessionBlocked),
        (ErrorKind::Other, false, InternalFault),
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
        (THREAD, TEXT, InternalFault),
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
        } else if matches!(case, 2 | 7 | 8 | 9) {
            InternalFault
        } else {
            SessionBusy
        };
        f.check(task, 0, &[Outcome::StartFailed { reason }]).await;
    }
}

#[tokio::test]
async fn rejection_reads_again_and_never_infers_missing_from_provider_text() {
    for (status, reason) in [
        ("idle", InternalFault),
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
        *wrong.pointer_mut("/params/turn/id").unwrap() = json!(OTHER);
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
                let _previous = done
                    .as_object_mut()
                    .unwrap()
                    .insert("id".into(), Value::Null);
                server.send(done).await;
                if status == "completed" {
                    Outcome::finished()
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
    f.terminal(task, Outcome::finished()).await;
    assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
}

#[tokio::test]
async fn resolution_of_one_typed_id_never_withdraws_the_other_and_replays_do_not_duplicate() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    let mut text = approval();
    let _previous = text
        .as_object_mut()
        .unwrap()
        .insert("id".into(), json!("0"));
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
    f.terminal(task, Outcome::finished()).await;
}

#[tokio::test]
async fn loaded_wait_survives_the_old_grace_deadline_until_custody_expires_it() {
    let f = Fixture::new();
    let mut peer = f.approvals();
    let (task, mut server) = f.started("idle").await;
    server.send(approval()).await;
    let ask = peer.asks.recv().await.unwrap();
    let mut unrelated = resolution();
    *unrelated.pointer_mut("/params/threadId").unwrap() = json!(OTHER);
    server.send(unrelated).await;
    for seconds in [59, 1] {
        f.clock.advance(Duration::from_secs(seconds)).unwrap();
        assert!(server.0.next().now_or_never().is_none());
        assert!(f.clock.active_waits().is_empty());
    }
    peer.expire(&ask);
    server.unanswered("Approval request timed out").await;
    server.send(completion("completed")).await;
    f.terminal(task, Outcome::finished()).await;
}

#[path = "native_held_prompt_test.rs"]
mod held_prompts;

impl Fixture {
    fn with_thread_owner(managed: bool) -> Self {
        let mut fixture = Self::new();
        if managed {
            Arc::get_mut(&mut fixture.runner).unwrap().holder = Arc::new(
                UnmaterializedThreadHolder::with_managed_access(Arc::new(RouterThread::default())),
            );
        }
        fixture
    }

    fn message_route(&self) -> crate::CodexAppServerDeliveryRoute {
        let backend = self.runner.backend.clone();
        let service = backend.endpoint.service_id.clone();
        let directory = crate::EndpointDirectory::new(service.clone());
        let admission = backend.gate.acquire().unwrap();
        directory.publish(serde_json::from_value(json!({
            "endpoint":backend.endpoint,"label":"fixture",
            "availability":{"state":"available","observedAt":"2026-10-11T00:00:00Z"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"n",
                "schemaDigest":admission.schemas().unwrap().schema_digest(),"generation":admission.generation()}]
        })).unwrap()).unwrap();
        crate::CodexAppServerDeliveryRoute::new(
            service,
            directory,
            backend,
            self.runner.holder.clone(),
        )
    }
}

/// A saved thread from the old Router starts with "user". A loaded Codex
/// ignores the resume override until the next turn.
async fn check_reviewer_on_input(
    fixture: &Fixture,
    managed: bool,
    held: Option<Server>,
    loaded: bool,
) {
    let mut reviewer = json!("user");
    let mut server = if let Some(server) = held {
        server
    } else {
        let mut server = fixture.server().await;
        let read = server.read().await;
        server
            .reply(&read, thread(if loaded { "idle" } else { "notLoaded" }))
            .await;
        let resume = server.request("thread/resume").await;
        let field = resume["params"].get("approvalsReviewer");
        assert_eq!(field, managed.then_some(&json!("auto_review")), "resume");
        if !loaded && let Some(value) = field {
            reviewer = value.clone();
        }
        let mut response = thread("idle");
        response["approvalsReviewer"] = reviewer.clone();
        server.reply(&resume, response).await;
        server
    };
    let start = server.request("turn/start").await;
    assert_eq!(start["params"]["threadId"], THREAD);
    let field = start["params"].get("approvalsReviewer");
    assert_eq!(
        field,
        managed.then_some(&json!("auto_review")),
        "turn/start"
    );
    if let Some(value) = field {
        reviewer = value.clone();
    }
    assert_eq!(reviewer, if managed { "auto_review" } else { "user" });
    server.reply(&start, json!({"turn":{"id":TURN}})).await;
    server.send(completion("completed")).await;
}

#[tokio::test]
async fn scheduled_input_upgrades_only_router_threads_including_held_and_loaded() {
    for (managed, held, loaded) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
        (true, true, true),
    ] {
        let fixture = Fixture::with_thread_owner(managed);
        let existing = if held {
            Some(fixture.held().await)
        } else {
            None
        };
        let task = fixture.spawn();
        check_reviewer_on_input(&fixture, managed, existing, loaded).await;
        fixture.terminal(task, Outcome::TurnFinished {}).await;
    }
}

#[tokio::test]
async fn message_input_upgrades_only_router_threads_including_held_and_loaded() {
    for (managed, held) in [(false, false), (true, false), (true, true)] {
        let fixture = Fixture::with_thread_owner(managed);
        let existing = if held {
            Some(fixture.held().await)
        } else {
            None
        };
        let route = fixture.message_route();
        let delivery = route.deliver_host_text(
            collaboration_protocol::SessionRef {
                endpoint: fixture.runner.backend.endpoint.clone(),
                session_id: THREAD.to_owned().try_into().unwrap(),
            },
            TEXT.to_owned().try_into().unwrap(),
            collaboration_protocol::MessageDelivery::Auto,
            OTHER.to_owned().try_into().unwrap(),
            agent_automation::AttemptId::generate(),
        );
        let (result, ()) = tokio::join!(
            delivery,
            check_reviewer_on_input(&fixture, managed, existing, true)
        );
        assert!(matches!(
            result.unwrap().receipt().outcome,
            collaboration_protocol::DeliveryOutcome::Started
                | collaboration_protocol::DeliveryOutcome::StartedOrSteered
        ));
        fixture.runner.holder.drain_host_tasks().await;
    }
}

#[tokio::test]
async fn recovery_resumes_only_router_threads_with_auto_review_without_new_input() {
    for managed in [false, true] {
        let fixture = Fixture::with_thread_owner(managed);
        let recovery = fixture
            .runner
            .recover_codex(THREAD, TURN, None, fixture.reports.as_ref());
        let peer = async {
            let mut server = fixture.server().await;
            let read = server.request("thread/read").await;
            server.reply(&read, json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"inProgress"}]},"approvalsReviewer":"user"})).await;
            let resume = server.request("thread/resume").await;
            assert_eq!(resume["params"]["threadId"], THREAD);
            let field = resume["params"].get("approvalsReviewer");
            assert_eq!(field, managed.then_some(&json!("auto_review")));
            let reviewer = field.cloned().unwrap_or_else(|| json!("user"));
            server.reply(&resume, json!({"thread":{"id":THREAD,"turns":[{"id":TURN,"status":"completed"}]},"approvalsReviewer":reviewer})).await;
            server
        };
        let (_, mut server) = tokio::join!(recovery, peer);
        fixture.reports.check(0, &[Outcome::TurnFinished {}]);
        assert!(!matches!(server.0.next().await, Some(Ok(Message::Text(_)))));
    }
}
