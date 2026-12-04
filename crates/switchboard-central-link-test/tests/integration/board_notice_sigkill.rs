//! Production mid-claim-transaction pre-commit `SIGKILL` proof for Mac board-notice handover
//! (`notices/DEL-01`, V1 Case 3 / R1). Lives in `switchboard-central-link-test`, the test crate
//! permitted by `BD1` to enable `switchboard-machine-core-store/test-support` commit pauses.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "Crash-consistency re-exec test fails loudly on unexpected child or SQLite state."
)]

use std::{
    future::Future,
    io::Write as _,
    os::unix::process::ExitStatusExt as _,
    path::Path,
    pin::Pin,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use central_link_client::{
    AdmittedConnection, CorrelatedReceiptResults, CorrelatedRequestReply, CorrelatedStatusReply,
    ImmediateRequestCommand, LinkLaneDisposition, LinkLaneEvent, ReadyLinkLane,
    RegisteredConnection, RequestStatusCommand, SubmitReceiptsCommand, ValidatedDeliveryOffer,
    WriteBatchCommand, WriteBatchDisposition,
};
use central_link_protocol::DeliveryMessage;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    InboxDecision, InboxStore, MachineLocalOutbox, MachineLocalStore,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyEventSink, CustodyTaskEvent, custody_task},
    flush_clock::FlushJitter,
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
    outbox_work::OutboxWork,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    sync::watch,
};
use workspace_ids::{MachineId, SessionId, SessionRef};
use workspace_model::{
    ChangeEvent, ChangePosition, ItemRef, Timestamp,
    central_mail::{MessageBody, MessageRecord, MessageSender, MessageState, NoticeItem},
};

const CHILD_DB_ENV: &str = "BOARD_NOTICE_MID_TX_SIGKILL_DB";
const MID_TX_PAUSED_MARKER: &str = "BOARD_NOTICE_MID_TX_SIGKILL_PAUSED";
const MACHINE: &str = "019f0000-0000-7000-8000-0000000000d1";
const WORKSPACE: &str = "019f0000-0000-7000-8000-0000000000e1";
const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000c9";
const MARK_MS: i64 = 1_763_380_800_000;
const TO_FIRST_MARK: Duration = Duration::from_secs(20);
const EXPECTED_WAITING_JSON: &str = r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"system"}"#;

struct IdleLane {
    admitted: watch::Sender<Option<AdmittedConnection>>,
    registered: watch::Sender<Option<RegisteredConnection>>,
}

impl IdleLane {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            admitted: watch::channel(None).0,
            registered: watch::channel(None).0,
        })
    }
}

impl ReadyLinkLane for IdleLane {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.admitted.subscribe()
    }

    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.registered.subscribe()
    }

    fn submit_write_batch(
        &self,
        _: WriteBatchCommand,
    ) -> Pin<Box<dyn Future<Output = WriteBatchDisposition> + Send + '_>> {
        Box::pin(std::future::pending())
    }

    fn submit_receipts(
        &self,
        _: SubmitReceiptsCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedReceiptResults>> + Send + '_>>
    {
        Box::pin(std::future::pending())
    }

    fn request_status(
        &self,
        _: RequestStatusCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedStatusReply>> + Send + '_>> {
        Box::pin(std::future::pending())
    }

    fn submit_immediate_request(
        &self,
        _: ImmediateRequestCommand,
    ) -> Pin<Box<dyn Future<Output = LinkLaneDisposition<CorrelatedRequestReply>> + Send + '_>>
    {
        Box::pin(std::future::pending())
    }

    fn next_event(&self) -> Pin<Box<dyn Future<Output = Option<LinkLaneEvent>> + Send + '_>> {
        Box::pin(std::future::pending())
    }
}

struct ZeroJitter;
impl FlushJitter for ZeroJitter {
    fn jitter_millis(&self, _: SyncTime) -> i64 {
        0
    }
}

struct IgnoreEvents;
impl CustodyEventSink for IgnoreEvents {
    fn record_event(&self, _: CustodyTaskEvent) {}
}

struct KnownAlpha;
impl RecipientSessionDirectory for KnownAlpha {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        let answer = if session_id.as_str() == "alpha" {
            RecipientSessionAnswer::KnownOnce
        } else {
            RecipientSessionAnswer::UnknownSession
        };
        Box::pin(std::future::ready(answer))
    }
}

struct RecordingPort {
    clock: Arc<ManualClock>,
    handed: Arc<Mutex<Vec<String>>>,
}

struct RecordingRun {
    clock: Arc<ManualClock>,
    handed: Arc<Mutex<Vec<String>>>,
}

impl ManagedNoticeRun for RecordingRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        let taken_at = self.clock.utc_now();
        notice.while_live(|| {
            for id in notice.board_notices() {
                self.handed.lock().unwrap().push(id.as_str().to_owned());
            }
        });
        Box::pin(async move { NoticeWriteOutcome::Written { taken_at } })
    }
}

impl ManagedNoticePort for RecordingPort {
    fn ready<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let clock = self.clock.clone();
        let handed = self.handed.clone();
        Box::pin(async move {
            Ok(Box::new(RecordingRun { clock, handed }) as Box<dyn ManagedNoticeRun>)
        })
    }
}

fn before_first_mark() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Timestamp::from_timestamp_millis(MARK_MS - 20_000).unwrap(),
    ))
}

fn read_delivery_state_json_strictly_readonly(database: &Path, message_id: &str) -> String {
    let sql = format!(
        "PRAGMA query_only = ON; SELECT delivery_state_json FROM inbox_messages WHERE message_id = '{message_id}';"
    );
    let output = std::process::Command::new("sqlite3")
        .arg("-batch")
        .arg("-noheader")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg(database)
        .arg(&sql)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "strictly read-only sqlite3 reopen failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

async fn run_child_mid_production_claim_tx(database: &Path) {
    let clock = before_first_mark();
    let machine: MachineId = MACHINE.parse().unwrap();
    let mut inbox_store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    let mut held = inbox_store.hold_next_board_claim_commit();
    let outbox = OutboxWork::new(
        Box::new(MachineLocalOutbox::new(
            MachineLocalStore::open(database).await.unwrap(),
        )),
        clock.clone(),
    );
    let custody = CustodyLink::new(
        IdleLane::new(),
        clock.clone(),
        Arc::new(ZeroJitter),
        outbox,
        RecipientInbox::new(inbox_store, machine, Arc::new(KnownAlpha), clock.clone()),
    )
    .with_notice_port(Arc::new(RecordingPort {
        clock: clock.clone(),
        handed: Arc::new(Mutex::new(Vec::new())),
    }));
    let (_calls, _group) = custody_task(custody, Arc::new(IgnoreEvents));
    clock.advance(TO_FIRST_MARK).unwrap();
    // Fires ONLY after production `compare_and_set_board_notice_handoffs` executed
    // `update_delivery` inside `BEGIN IMMEDIATE` and paused immediately before `commit()`.
    held.until_held().await.unwrap();
    println!("{MID_TX_PAUSED_MARKER}");
    let _ = std::io::stdout().flush();
    let _keep_held = held;
    std::future::pending::<()>().await;
}

fn spawn_child(database: &Path) -> (Child, Lines<BufReader<ChildStdout>>) {
    let (_, module) = module_path!()
        .split_once("::")
        .expect("missing integration test module path");
    let selector = format!(
        "{module}::sigkill_mid_production_claim_transaction_preserves_waiting_pre_image_on_readonly_reopen"
    );
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--nocapture"])
        .env(CHILD_DB_ENV, database)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    (child, lines)
}

async fn wait_for_marker(lines: &mut Lines<BufReader<ChildStdout>>, prefix: &str) {
    while let Some(line) = lines.next_line().await.unwrap() {
        if line.strip_prefix(prefix).is_some() {
            return;
        }
    }
    panic!("re-exec'd child exited before emitting required marker {prefix:?}");
}

#[tokio::test]
async fn sigkill_mid_production_claim_transaction_preserves_waiting_pre_image_on_readonly_reopen() {
    if let Some(database) = std::env::var_os(CHILD_DB_ENV) {
        run_child_mid_production_claim_tx(Path::new(&database)).await;
        return;
    }

    // Arrange: seed a Waiting board notice in machine_local.sqlite and capture exact pre-image.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    let machine: MachineId = MACHINE.parse().unwrap();
    let record = MessageRecord {
        message_id: ALPHA_BOARD.parse().unwrap(),
        sender: MessageSender::Central,
        target: SessionRef {
            machine_id: machine.clone(),
            session_id: "alpha".parse().unwrap(),
        },
        body: MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id: WORKSPACE.parse().unwrap(),
                thread_id: None,
                change_id: "019f0000-0000-7000-8001-0000000000c9".parse().unwrap(),
                position: ChangePosition::try_from(1).unwrap(),
                item: ItemRef::Post("019f0000-0000-7000-8002-0000000000c9".parse().unwrap()),
                actor: "019f0000-0000-7000-8000-0000000000e2".parse().unwrap(),
                event: ChangeEvent::Posted,
            }],
        },
        state: MessageState::Queued,
        source: None,
        created_at: clock.utc_now(),
        updated_at: clock.utc_now(),
    };
    let offer =
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None).unwrap();
    let mut seeder = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&database).await.unwrap()),
        machine.clone(),
        Arc::new(KnownAlpha),
        clock.clone(),
    );
    assert_eq!(
        seeder.receive_offer(offer, clock.utc_now()).await.unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Accepted,
        }
    );
    let expected_pre_image = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(expected_pre_image, EXPECTED_WAITING_JSON);

    // Act: launch real child custody process whose production `compare_and_set_board_notice_handoffs`
    // transaction executes `update_delivery` inside `BEGIN IMMEDIATE` and pauses immediately before
    // `transaction.commit()`, then kill the actual owning writer process with real OS SIGKILL.
    let (mut child, mut lines) = spawn_child(&database);
    wait_for_marker(&mut lines, MID_TX_PAUSED_MARKER).await;
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "owning custody writer must terminate via OS SIGKILL, got {status}"
    );

    // Assert (strictly read-only reopen before any store open/migration/recovery): uncommitted
    // production claim write rolled back byte-for-byte to the captured Waiting pre-image.
    let raw_state = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(
        raw_state, expected_pre_image,
        "strictly read-only reopen must match exact captured pre-image"
    );

    // Act & Assert (post-crash restart): fresh custody hands the notice cleanly once and settles
    // it durably to completed (`Handed`).
    let restart_clock = before_first_mark();
    let handed = Arc::new(Mutex::new(Vec::new()));
    let custody = CustodyLink::new(
        IdleLane::new(),
        restart_clock.clone(),
        Arc::new(ZeroJitter),
        OutboxWork::new(
            Box::new(MachineLocalOutbox::new(
                MachineLocalStore::open(&database).await.unwrap(),
            )),
            restart_clock.clone(),
        ),
        RecipientInbox::new(
            InboxStore::new(MachineLocalStore::open(&database).await.unwrap()),
            machine,
            Arc::new(KnownAlpha),
            restart_clock.clone(),
        ),
    )
    .with_notice_port(Arc::new(RecordingPort {
        clock: restart_clock.clone(),
        handed: handed.clone(),
    }));
    let (_calls, group) = custody_task(custody, Arc::new(IgnoreEvents));
    restart_clock.advance(TO_FIRST_MARK).unwrap();
    let mut observer = InboxStore::new(MachineLocalStore::open(&database).await.unwrap());
    for _ in 0..2_000 {
        let scan = observer.scan_board_notice_handoffs().await.unwrap();
        if scan.healthy.is_empty() && scan.corrupt_rows.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    group.request_stop();
    group.join().await.unwrap();

    assert_eq!(*handed.lock().unwrap(), vec![ALPHA_BOARD.to_owned()]);
    assert_eq!(
        read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD),
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"completed"},"family":"system"}"#
    );
}
