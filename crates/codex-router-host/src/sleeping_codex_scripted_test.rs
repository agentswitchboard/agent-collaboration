//! The native server is scripted. The delivery, permission, custody and
//! completion paths run in process without an installed Codex executable.
use super::codex_host_fixture::{CENTRAL, RexFallback};
use super::*;
use crate::{
    composite_approval_notice_delivery::CompositeApprovalNoticeDeliveryPort,
    external_provider_supervisor::single_notice_prompt, host_push_delivery::HostPushDelivery,
};
use codex_native_integration::{NativeOperation, NativePayloadSchemas, NativeSchemaBundle};
use collaboration_protocol::{DeliveryOutcome, DeliveryRejectionReason as Reason};
use futures_util::{FutureExt, SinkExt, StreamExt};
use router_clock::ManualClock;
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_message_custody::fallback_nudge::WaitingFallbackPayload;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalNoticeDeliveryPort, CentralSessionId,
};
use switchboard_rex_delivery::{
    domain::RexInteractiveHarness,
    registrar::{RexBindRequest, RexBindingRegistrar},
    test_support::FakeRex,
};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use workspace_ids::MessageId;

const APPROVAL: &str = "019f0000-0000-7000-8000-00000000b002";
const MESSAGE: &str = "019a0000-0000-7000-8000-000000000013";
const CWD: &str = "/work";
const EXTRA: &str = "/extra";
type Socket = WebSocketStream<UnixStream>;

fn schemas(queue: bool) -> Arc<NativePayloadSchemas> {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadTurnsList",
    ]
    .into_iter()
    .chain(queue.then_some("ThreadQueueAdd"))
    {
        for suffix in ["Params", "Response"] {
            definitions.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    let document = json!({"definitions":{"v2":definitions,"ServerRequest":{"type":"object"},"ServerNotification":{"type":"object"}}});
    let bundle = NativeSchemaBundle::from_documents(std::collections::BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".into(),
        serde_json::to_vec(&document).unwrap(),
    )]))
    .unwrap();
    let schemas = NativePayloadSchemas::from_bundle(&bundle).unwrap();
    assert_eq!(schemas.supports_operation(NativeOperation::QueueAdd), queue);
    assert!(schemas.supports_server_messages());
    Arc::new(schemas)
}

#[derive(Clone, Copy)]
enum Policy {
    ReadOnly,
    Workspace,
    Unknown,
}

impl Policy {
    fn stored(self) -> Value {
        match self {
            Self::Unknown => return json!({"type":"unknown-test-profile"}),
            Self::ReadOnly => return json!({"type":"read-only"}),
            Self::Workspace => {}
        }
        let mut entries =
            vec![json!({"path":{"type":"special","value":{"kind":"root"}},"access":"read"})];
        for path in [CWD, EXTRA, EXTRA, CWD] {
            entries.push(json!({"path":{"type":"path","path":path},"access":"write"}));
        }
        for root in [CWD, EXTRA] {
            for name in [".git", ".agents", ".codex", ".aws", ".git", ".agents"] {
                entries.push(
                    json!({"path":{"type":"path","path":format!("{root}/{name}")},
                    "access":"read","missing_path_behavior":"skip"}),
                );
            }
        }
        json!({"type":"managed","file_system":{"type":"restricted","entries":entries},"network":"enabled"})
    }

    fn resume(self) -> (Value, Value) {
        let (mode, sandbox) = match self {
            Self::ReadOnly => (
                "read-only",
                json!({"type":"readOnly","networkAccess":false}),
            ),
            Self::Workspace => (
                "workspace-write",
                json!({"type":"workspaceWrite","writableRoots":[EXTRA],
                "networkAccess":true,"excludeTmpdirEnvVar":true,"excludeSlashTmp":true}),
            ),
            Self::Unknown => panic!("unknown settings cannot be resumed"),
        };
        let mut params =
            json!({"threadId":SESSION,"approvalPolicy":"on-request","sandbox":mode,"cwd":CWD});
        if matches!(self, Self::Workspace) {
            params["config"] = json!({"sandbox_workspace_write":{"writable_roots":[EXTRA],"network_access":true,
                "exclude_tmpdir_env_var":true,"exclude_slash_tmp":true}});
        }
        (
            params,
            json!({"thread":{"id":SESSION,"status":{"type":"idle"},"turns":[]},
            "cwd":CWD,"approvalPolicy":"on-request","sandbox":sandbox}),
        )
    }
}

struct Fixture {
    push: Arc<HostPushDelivery>,
    clock: Arc<ManualClock>,
    fallback: Arc<RexFallback>,
    rex: Arc<FakeRex>,
    listener: UnixListener,
    policy: Policy,
    db: SqliteConnection,
    _root: tempfile::TempDir,
}

impl Fixture {
    async fn new(policy: Policy, queue: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let clock = manual_clock();
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(home.join("state_5.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
        sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, approval_mode TEXT, sandbox_policy TEXT, cwd TEXT)")
            .execute(&mut db).await.unwrap();
        sqlx::query("INSERT INTO threads VALUES (?,0,'on-request',?,?)")
            .bind(SESSION)
            .bind(policy.stored().to_string())
            .bind(CWD)
            .execute(&mut db)
            .await
            .unwrap();

        let socket = home.join("rpc.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let rex = Arc::new(FakeRex::default());
        let fallback = Arc::new(RexFallback::default());
        let push = codex_host_fixture::assemble(
            &home,
            schemas(queue),
            clock.clone(),
            rex.clone(),
            fallback.clone(),
        )
        .await;
        Self {
            push,
            clock,
            fallback,
            rex,
            listener,
            policy,
            db,
            _root: root,
        }
    }

    async fn direct(&self, mode: NativeMessageDelivery) -> NativeDeliveryResult {
        self.push
            .routes
            .codex_route
            .deliver_host_text(
                codex_target(),
                "direct".to_owned().try_into().unwrap(),
                mode,
                SESSION.to_owned().try_into().unwrap(),
                SESSION.to_owned().try_into().unwrap(),
            )
            .await
            .unwrap()
    }

    async fn approval(&self) -> Answer {
        let port = CompositeApprovalNoticeDeliveryPort::new(
            Some(MACHINE.parse().unwrap()),
            self.push.credentials.clone(),
            self.push.clone(),
        );
        port.deliver_notice(
            CENTRAL.parse::<CentralSessionId>().unwrap(),
            APPROVAL.parse().unwrap(),
        )
        .await
    }

    async fn wake(&self) -> WakeHandoverOutcome {
        self.push
            .wake_port(&MACHINE.parse().unwrap())
            .deliver_wake(wake_request(MessageDelivery::Queue, false))
            .await
            .unwrap()
    }
}

// A Host admission check and the subsequent write open separate connections.
#[derive(Clone, Copy, Debug)]
enum Exchange<'a> {
    Inspect(&'static str),
    WriterConflict,
    Start(&'a str, &'static str),
    Queue(&'a str),
}
use Exchange::{Inspect, Queue, Start, WriterConflict};

async fn receive(socket: &mut Socket, method: &str) -> Value {
    let frame = socket.next().await.expect("missing request").unwrap();
    let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(request["method"], method, "unexpected Codex operation");
    request
}

async fn send(socket: &mut Socket, value: Value) {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn expect_closed(mut socket: Socket) {
    if let Some(Ok(frame)) = socket.next().await {
        assert!(frame.is_close(), "unexpected extra RPC: {frame}");
    }
}

async fn complete(mut socket: Socket, turn: &str) {
    send(
        &mut socket,
        json!({"method":"turn/completed","params":{
            "threadId":SESSION,"turn":{"id":turn,"status":"completed"}
        }}),
    )
    .await;
    expect_closed(socket).await;
}

impl Fixture {
    async fn serve(&self, step: Exchange<'_>) -> Socket {
        let (stream, _) = self.listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let init = receive(&mut socket, "initialize").await;
        assert_eq!(init["params"]["capabilities"]["experimentalApi"], true);
        send(&mut socket, json!({"id":init["id"],"result":{}})).await;
        receive(&mut socket, "initialized").await;
        let read = receive(&mut socket, "thread/read").await;
        assert_eq!(
            read["params"],
            json!({"threadId":SESSION,"includeTurns":false})
        );
        let status = match step {
            Inspect(status) => status,
            Queue(_) => "active",
            Start(..) | WriterConflict => "notLoaded",
        };
        send(
            &mut socket,
            json!({"id":read["id"],"result":{"thread":{"id":SESSION,"status":{"type":status}}}}),
        )
        .await;
        if matches!(step, Inspect(_)) {
            return socket;
        }
        if !matches!(step, Queue(_)) {
            let resume = receive(&mut socket, "thread/resume").await;
            let (expected, result) = self.policy.resume();
            assert_eq!(resume["params"], expected);
            if matches!(step, WriterConflict) {
                send(&mut socket,json!({"id":resume["id"],"error":{"code":-32600,"message":format!("thread {SESSION} already has an active writer")}})).await;
                return socket;
            }
            send(&mut socket, json!({"id":resume["id"],"result":result})).await;
        }
        let (method, text, reply) = match step {
            Start(text, turn) => ("turn/start", text, json!({"turn":{"id":turn}})),
            Queue(text) => (
                "thread/queue/add",
                text,
                json!({"queuedSubmission":{"id":"queued"}}),
            ),
            Inspect(_) | WriterConflict => panic!("unexpected input on {step:?}"),
        };
        let input = receive(&mut socket, method).await;
        let correlation = input["params"]["clientUserMessageId"].as_str().unwrap();
        assert_eq!(
            uuid::Uuid::parse_str(correlation)
                .unwrap()
                .get_version_num(),
            7
        );
        assert_eq!(
            input["params"],
            json!({"threadId":SESSION,"clientUserMessageId":correlation,
            "input":[{"type":"text","text":text}]})
        );
        send(&mut socket, json!({"id":input["id"],"result":reply})).await;
        socket
    }

    // Poll the real caller and its peer together. A missing connection or an
    // extra dial fails here, even if the caller happens to return the right verdict.
    async fn drive<T>(
        &self,
        steps: &[Exchange<'_>],
        action: impl Future<Output = T>,
    ) -> (T, Option<Socket>) {
        let mut action = Box::pin(action);
        let mut held = None;
        let mut closing = Vec::new();
        for &step in steps {
            let socket = tokio::select! {
                biased;
                socket = self.serve(step) => socket,
                _ = &mut action => panic!("delivery ended before {step:?}"),
            };
            if matches!(step, Start(..)) {
                assert!(held.replace(socket).is_none());
            } else {
                closing.push(socket);
            }
        }
        let result = tokio::select! {
            biased;
            _ = self.listener.accept() => panic!("unexpected native connection"),
            result = async {
                let (result, ()) = tokio::join!(action, async {
                    for socket in closing { expect_closed(socket).await; }
                });
                result
            } => result,
        };
        (result, held)
    }

    async fn check<T>(&self, steps: &[Exchange<'_>], action: impl Future<Output = T>) -> T {
        let (result, held) = self.drive(steps, action).await;
        if let Some(socket) = held {
            let Some(Start(_, turn)) = steps.last() else {
                panic!("expected a started turn")
            };
            complete(socket, turn).await;
        }
        result
    }

    async fn expect_wake(&self, steps: &[Exchange<'_>]) {
        let outcome = self.check(steps, self.wake()).await;
        assert_eq!(outcome, self.accepted());
    }

    async fn expect_refusal(
        &self,
        step: Exchange<'_>,
        mode: NativeMessageDelivery,
        reason: Reason,
    ) {
        let result = self.check(&[step], self.direct(mode)).await;
        assert_eq!(
            result.unsent_cause(),
            Some(UnsentCause::for_rejection(reason))
        );
        assert!(matches!(
            result.receipt().outcome,
            DeliveryOutcome::NotSubmitted { .. }
        ));
    }

    fn accepted(&self) -> WakeHandoverOutcome {
        WakeHandoverOutcome::Accepted {
            accepted_at: self.clock.utc_now(),
        }
    }

    async fn check_rex(&self) {
        let services = self.push.rex.clone().unwrap();
        let target = mail_target(MACHINE);
        RexBindingRegistrar {
            services: services.clone(),
            enabled: true,
        }
        .bind(RexBindRequest {
            session: target.clone(),
            harness: RexInteractiveHarness::Codex,
            server: "unix:///private/test.sock",
            block: "block:019f0000-0000-7000-8000-000000000001",
            peer_uid: 501,
            peer_pid: 41,
        })
        .await
        .unwrap();
        let probe = [Inspect("notLoaded")];
        self.rex.state().failure = Some("ps");
        assert_eq!(
            services.live_terminal_status(&target).await,
            LiveTerminalPresence::Unknown
        );
        assert_eq!(
            self.check(&probe, self.wake()).await,
            WakeHandoverOutcome::Deferred
        );
        assert!(self.fallback.0.lock().unwrap().is_empty());
        self.rex.state().failure = None;
        assert_eq!(
            services.live_terminal_status(&target).await,
            LiveTerminalPresence::Live
        );
        assert_eq!(
            self.check(&probe, self.wake()).await,
            WakeHandoverOutcome::Deferred
        );
        let hints = std::mem::take(&mut *self.fallback.0.lock().unwrap());
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].target, target);
        assert!(
            matches!(&hints[0].payload,WaitingFallbackPayload::Wake{message_ids} if message_ids==&[MESSAGE.parse::<MessageId>().unwrap()])
        );
        self.rex.state().started = None;
    }
}

fn wake_text() -> String {
    format!("⏰ Router wake @Fixture · \"check the build\" · router://{MACHINE}/push/{MESSAGE}")
}

#[tokio::test]
async fn sleeping_codex_scripted_wake_inbox_approval_writer_and_busy_queue() {
    let fixture = Fixture::new(Policy::ReadOnly, true).await;
    fixture
        .expect_refusal(
            WriterConflict,
            NativeMessageDelivery::Auto,
            Reason::LiveElsewhere,
        )
        .await;
    fixture.check_rex().await;
    let sleeping = Inspect("notLoaded");
    let wake = wake_text();
    fixture.expect_wake(&[sleeping, Start(&wake, "wake")]).await;
    let inbox = async {
        let target = mail_target(MACHINE);
        let (notice, _authority) = claimed_notice(&fixture.clock, target.clone());
        let port = fixture.push.notice_port(&target.machine_id);
        let run = port.ready(&target).await.unwrap();
        run.offer(notice).await
    };
    let text = "You have 1 new message. Read them with message_inbox.";
    assert_eq!(
        fixture
            .check(&[sleeping, Start(text, "inbox")], inbox)
            .await,
        NoticeWriteOutcome::Written {
            taken_at: fixture.clock.utc_now()
        }
    );
    let approval = single_notice_prompt(&APPROVAL.parse().unwrap());
    assert!(approval.contains(APPROVAL));
    let steps = [sleeping, Start(&approval, "approval")];
    assert_eq!(
        fixture.check(&steps, fixture.approval()).await,
        Answer::Received
    );
    fixture
        .expect_wake(&[Inspect("active"), Queue(&wake)])
        .await;
    assert!(fixture.fallback.0.lock().unwrap().is_empty());

    let busy = Fixture::new(Policy::ReadOnly, false).await;
    let port = busy.push.wake_port(&MACHINE.parse().unwrap());
    let rescan = port.wake_rescan().unwrap();
    let (accepted, held) = busy
        .drive(&[sleeping, Start(&wake, "held")], busy.wake())
        .await;
    assert_eq!(accepted, busy.accepted());
    let active = Inspect("active");
    busy.expect_refusal(
        active,
        NativeMessageDelivery::Queue,
        Reason::QueueUnsupported,
    )
    .await;
    assert_eq!(
        busy.check(&[active, active], busy.wake()).await,
        WakeHandoverOutcome::Deferred
    );
    assert!(rescan.notified().now_or_never().is_none());
    complete(held.unwrap(), "held").await;
    assert!(rescan.notified().now_or_never().is_some());
    busy.expect_wake(&[sleeping, Start(&wake, "retried")]).await;
    assert!(busy.fallback.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sleeping_codex_scripted_custom_workspace_survives_delivery_and_archive_stops_both_composites()
 {
    let mut fixture = Fixture::new(Policy::Workspace, true).await;
    let sleeping = Inspect("notLoaded");
    fixture
        .expect_wake(&[sleeping, Start(&wake_text(), "custom")])
        .await;
    let updated = sqlx::query("UPDATE threads SET archived=1 WHERE id=?")
        .bind(SESSION)
        .execute(&mut fixture.db)
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    let target = mail_target(MACHINE);
    let directory = &fixture.push.directory;
    for kind in [DeliveryKind::Message, DeliveryKind::Wake] {
        let saved = directory.saved_delivery(&target.session_id, kind).await;
        assert_eq!(saved, SavedDelivery::Closed);
    }
    let notices = fixture.push.notice_port(&target.machine_id);
    let ready = fixture.check(&[sleeping], notices.ready(&target)).await;
    assert_eq!(ready.err(), Some(NoticeDeferred::NoWayIn));
    assert_eq!(
        fixture.check(&[], fixture.approval()).await,
        Answer::NotHere
    );
    assert_eq!(
        fixture.check(&[], fixture.wake()).await,
        WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed)
    );
    assert!(fixture.fallback.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sleeping_codex_scripted_unknown_saved_policy_never_resumes_or_starts() {
    let fixture = Fixture::new(Policy::Unknown, true).await;
    let read = Inspect("notLoaded");
    fixture
        .expect_refusal(
            read,
            NativeMessageDelivery::Auto,
            Reason::SettingsUnresolved,
        )
        .await;
    let path = fixture._root.path().join("warnings.log");
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(std::fs::File::create(&path).unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    assert_eq!(
        fixture.check(&[read, read], fixture.wake()).await,
        WakeHandoverOutcome::Deferred
    );
    let log = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        log.matches("Saved Codex permissions could not be verified")
            .count(),
        1
    );
    assert!(!log.contains("unknown-test-profile"));
    assert!(fixture.fallback.0.lock().unwrap().is_empty());
}
