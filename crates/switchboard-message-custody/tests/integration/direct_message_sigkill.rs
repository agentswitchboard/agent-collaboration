//! DEL-04 R15. Observe the crashed writer's SQLite image before any recovery can run.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "Crash-consistency re-exec integration tests fail loudly on unexpected child/store state."
)]

use central_link_client::{CorrelatedReceiptResults, LinkLaneDisposition};
use central_link_protocol::{ReceiptKind, ReceiptResult};
use router_clock::{ManualClock, RuntimeClock};
use std::{
    io::Write as _, os::unix::process::ExitStatusExt as _, path::Path, process::Stdio, sync::Arc,
};

use switchboard_machine_core_store::{DirectHandoff, NoticeAttemptId};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};
use workspace_ids::SessionRef;

use super::{
    batch_limits::custody_with_store,
    batch_replay::{ScriptedBatchLane, new_admission},
    board_notice_fixtures::{
        MINUTE, ScriptedNoticePort, TO_FIRST_MARK, before_first_mark, custody_over, direct_offer,
        inbox, keep, start, stop, written,
    },
    direct_message_v4_cases::{assert_alpha_inbox, handoff, open_inbox, single_notice, until_seen},
    inbox_custody::recipient_session,
};

const CHILD_DB_ENV: &str = "DIRECT_SIGKILL_DB";
const CHILD_MODE_ENV: &str = "DIRECT_SIGKILL_MODE";
const MODE_PRE_CLAIM: &str = "pre-claim";
const MODE_POST_CLAIM: &str = "post-claim";
const PRE_CLAIM_READY_MARKER: &str = "DIRECT_SIGKILL_PRE_CLAIM_READY";
const POST_CLAIM_WRITING_PREFIX: &str = "DIRECT_SIGKILL_POST_CLAIM_WRITING:";
const ALPHA_DIRECT: &str = "019f0000-0000-7000-8000-0000000000c1";
const BRAVO_CANARY_1: &str = "019f0000-0000-7000-8000-0000000000c2";
const BRAVO_CANARY_2: &str = "019f0000-0000-7000-8000-0000000000c3";
const EXPECTED_WAITING_JSON: &str = r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"direct"}"#;

/// Port used inside the re-exec'd child process to pause at the exact pre-claim (`ready`) or
/// post-claim (`offer`) cut point until the parent delivers OS `SIGKILL`.
struct CrashCutPort {
    pause_before_claim: bool,
}

struct PauseInOfferRun;

impl ManagedNoticeRun for PauseInOfferRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        let attempt = String::from(notice.attempt());
        println!("{POST_CLAIM_WRITING_PREFIX}{attempt}");
        std::io::stdout().flush().unwrap();
        Box::pin(std::future::pending())
    }
}

impl ManagedNoticePort for CrashCutPort {
    fn ready<'a>(
        &'a self,
        _target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        if self.pause_before_claim {
            println!("{PRE_CLAIM_READY_MARKER}");
            std::io::stdout().flush().unwrap();
            return Box::pin(std::future::pending());
        }
        Box::pin(async { Ok(Box::new(PauseInOfferRun) as Box<dyn ManagedNoticeRun>) })
    }
}

async fn run_child_until_killed(database: &Path, pause_before_claim: bool) {
    let clock = before_first_mark();
    let machine = recipient_session().machine_id;
    let lane = Arc::new(ScriptedBatchLane::new(
        new_admission(machine.clone(), clock.clone()),
        clock.clone(),
        Default::default(),
    ));
    // Keep the independent Delivered receipt pump from changing the crash image.
    lane.set_connected(None);
    let custody: CustodyLink =
        custody_with_store(database, lane, clock.clone(), clock.clone(), machine)
            .await
            .with_notice_port(Arc::new(CrashCutPort { pause_before_claim }));
    let _running = start(custody);
    clock.advance(TO_FIRST_MARK).unwrap();
    // Hold the process alive at the cut point until the parent sends SIGKILL.
    std::future::pending::<()>().await;
}

fn spawn_crash_child(
    test_fn: &str,
    database: &Path,
    mode: &str,
) -> (Child, Lines<BufReader<ChildStdout>>) {
    let (_, module) = module_path!()
        .split_once("::")
        .expect("missing integration test module path");
    let selector = format!("{module}::{test_fn}");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &selector, "--nocapture"])
        .env(CHILD_DB_ENV, database)
        .env(CHILD_MODE_ENV, mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    (child, lines)
}

async fn wait_for_marker(lines: &mut Lines<BufReader<ChildStdout>>, prefix: &str) -> String {
    while let Some(line) = lines.next_line().await.unwrap() {
        if let Some(payload) = line.strip_prefix(prefix) {
            return payload.to_owned();
        }
    }
    panic!("re-exec'd child exited before emitting required marker {prefix:?}");
}

/// Strictly read-only SQLite inspection (`PRAGMA query_only = ON`) BEFORE any
/// `MachineLocalStore::open`, migration, maintenance, or custody recovery runs on the crashed
/// database file. Using `PRAGMA query_only = ON` forbids all SQL mutations while still permitting
/// SQLite's WAL lock recovery after an unclean writer `SIGKILL`.
fn first_image(database: &Path) -> String {
    let sql = format!(
        "PRAGMA query_only = ON; SELECT delivery_state_json FROM inbox_messages WHERE message_id = '{ALPHA_DIRECT}';"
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
    let output = String::from_utf8(output.stdout).unwrap();
    output.strip_suffix('\n').unwrap().to_owned()
}

async fn kill_at_marker(database: &Path, test: &str, mode: &str, marker: &str) -> String {
    let (mut child, mut lines) = spawn_crash_child(test, database, mode);
    let payload = wait_for_marker(&mut lines, marker).await;
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(status.signal(), Some(9), "expected SIGKILL, got {status}");
    payload
}

async fn seed_waiting(database: &Path) -> String {
    keep(
        database,
        &before_first_mark(),
        vec![direct_offer(ALPHA_DIRECT, "alpha")],
    )
    .await;
    let image = first_image(database);
    assert_eq!(image, EXPECTED_WAITING_JSON);
    image
}

#[tokio::test]
async fn direct_sigkill_before_claim_commit_preserves_waiting_pre_image_on_first_reopen() {
    if let Some(database) = std::env::var_os(CHILD_DB_ENV) {
        assert_eq!(std::env::var(CHILD_MODE_ENV).unwrap(), MODE_PRE_CLAIM);
        return run_child_until_killed(Path::new(&database), true).await;
    }
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let before = seed_waiting(&database).await;

    kill_at_marker(
        &database,
        "direct_sigkill_before_claim_commit_preserves_waiting_pre_image_on_first_reopen",
        MODE_PRE_CLAIM,
        PRE_CLAIM_READY_MARKER,
    )
    .await;
    assert_eq!(first_image(&database), before);

    let clock = before_first_mark();
    let port = ScriptedNoticePort::new([("alpha", vec![written(&clock)])]);
    let running = start(custody_over(&database, &clock, port.clone()).await);
    clock.advance(TO_FIRST_MARK).unwrap();
    until_seen(&mut open_inbox(&database).await, ALPHA_DIRECT).await;
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.ready_order(), ["alpha"]);
    assert_eq!(port.offered(), [single_notice("alpha")]);
}

// Seen canaries owe receipts of their own. Check every outstanding receipt before
// acknowledging it so a spurious Seen for the interrupted write cannot be hidden.
async fn settle_canary_receipts(database: &Path, clock: &Arc<ManualClock>) {
    let mut recipient = inbox(database, clock).await;
    let connection = new_admission(recipient_session().machine_id, clock.clone()).connection;
    if let Some(frame) = recipient.prepare_receipts(&connection).await.unwrap() {
        let command = frame.command(clock.monotonic_now().after(MINUTE));
        for receipt in command.receipts.receipts() {
            if receipt.message_id.as_str() == ALPHA_DIRECT {
                assert!(matches!(receipt.kind, ReceiptKind::Delivered { .. }));
            } else {
                assert!(matches!(
                    receipt.message_id.as_str(),
                    BRAVO_CANARY_1 | BRAVO_CANARY_2
                ));
            }
        }
        let reply = CorrelatedReceiptResults {
            correlation_id: command.correlation_id,
            results: vec![ReceiptResult::Recorded; command.receipts.receipts().len()],
        };
        let outcome = recipient
            .settle_receipts(
                frame,
                Some(&connection),
                LinkLaneDisposition::Answered {
                    accepted_at: clock.monotonic_now(),
                    reply,
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            switchboard_message_custody::receipt_delivery::ReceiptFrameOutcome::Confirmed { .. }
        ));
    }
}

#[tokio::test]
async fn direct_sigkill_after_claim_commit_preserves_writing_image_and_suppresses_retry() {
    if let Some(database) = std::env::var_os(CHILD_DB_ENV) {
        assert_eq!(std::env::var(CHILD_MODE_ENV).unwrap(), MODE_POST_CLAIM);
        return run_child_until_killed(Path::new(&database), false).await;
    }
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    seed_waiting(&database).await;

    let payload = kill_at_marker(
        &database,
        "direct_sigkill_after_claim_commit_preserves_writing_image_and_suppresses_retry",
        MODE_POST_CLAIM,
        POST_CLAIM_WRITING_PREFIX,
    )
    .await;
    let attempt = NoticeAttemptId::try_from(payload).unwrap();
    let expected = format!(
        r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"pending"}},"handoff":{{"kind":"direct","state":{{"kind":"writing","attempt":"{}"}}}},"family":"direct"}}"#,
        String::from(attempt)
    );
    assert_eq!(first_image(&database), expected);

    let clock = before_first_mark();
    let port = ScriptedNoticePort::new([("bravo", vec![written(&clock), written(&clock)])]);
    let running = start(custody_over(&database, &clock, port.clone()).await);
    let mut store = open_inbox(&database).await;
    super::wait_for_stored_handoff(
        &format!("interrupted direct message {ALPHA_DIRECT} to recover to NotKnown"),
        async || handoff(&mut store, ALPHA_DIRECT).await,
        |state| *state == DirectHandoff::NotKnown,
    )
    .await;
    assert_eq!(
        handoff(&mut store, ALPHA_DIRECT).await,
        DirectHandoff::NotKnown
    );
    assert!(!store.has_handoff_receipt_owed().await.unwrap());
    for (canary, advance) in [(BRAVO_CANARY_1, TO_FIRST_MARK), (BRAVO_CANARY_2, MINUTE)] {
        keep(&database, &clock, vec![direct_offer(canary, "bravo")]).await;
        clock.advance(advance).unwrap();
        until_seen(&mut store, canary).await;
        assert_eq!(
            handoff(&mut store, ALPHA_DIRECT).await,
            DirectHandoff::NotKnown
        );
    }
    let failures = stop(running).await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(port.ready_order(), ["bravo", "bravo"]);
    assert_eq!(
        port.offered(),
        [single_notice("bravo"), single_notice("bravo")]
    );
    settle_canary_receipts(&database, &clock).await;
    assert!(!store.has_handoff_receipt_owed().await.unwrap());
    assert_eq!(
        handoff(&mut store, ALPHA_DIRECT).await,
        DirectHandoff::NotKnown
    );
    assert_alpha_inbox(&mut store, &clock, &[(ALPHA_DIRECT, "ship it")]).await;
}
