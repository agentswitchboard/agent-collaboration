//! Real OS `SIGKILL` crash-consistency proofs for durable Mac board-notice handover
//! (`notices/DEL-01`, V1 Case 3 / R1):
//!
//! - Cut A1 (pre-claim uncommitted SQLite write `SIGKILL`): an owning writer process holds an
//!   uncommitted `BEGIN IMMEDIATE` update on `inbox_messages.delivery_state_json` and is killed
//!   with real OS `SIGKILL` (`signal == Some(9)`). A strictly read-only `sqlite3 -readonly`
//!   reopen BEFORE any store open/migration/recovery verifies the exact `"pending"` (`Waiting`)
//!   pre-image.
//! - Cut A2 (pre-claim `HandoverRunner` `SIGKILL`): killing the custody process inside `ready()`
//!   before `commit_board_notice_handoffs` preserves the exact `"pending"` (`Waiting`) pre-image
//!   on strictly read-only reopen, and a restarted custody unit hands the notice cleanly once.
//! - Cut B (post-claim / mid-external-write `SIGKILL`): killing the custody process after durable
//!   `BoardNoticeHandoff::Writing { attempt }` commits and inside `offer()` preserves the exact
//!   `Writing { attempt }` claim image on strictly read-only reopen BEFORE recovery, and startup
//!   recovery settles it to `BoardNoticeHandoff::NotKnown`; two active canary passes then prove
//!   subsequent marks run and suppress any second external write for the recovered notice.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "Crash-consistency re-exec integration tests fail loudly on unexpected child/store state."
)]

use std::{
    io::Write as _, os::unix::process::ExitStatusExt as _, path::Path, process::Stdio, sync::Arc,
};

use switchboard_machine_core_store::{BoardNoticeHandoff, NoticeAttemptId};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt as _, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};
use workspace_ids::SessionRef;

use super::{
    batch_limits::custody_with_store,
    batch_replay::{ScriptedBatchLane, new_admission},
    board_notice_fixtures::{
        MINUTE, OfferedNotice, ScriptedNoticePort, TO_FIRST_MARK, before_first_mark, board_offer,
        board_text, custody_over, keep, start, step, stop, until_board_steps, written,
    },
    inbox_custody::recipient_session,
};

const CHILD_DB_ENV: &str = "BOARD_NOTICE_SIGKILL_DB";
const CHILD_MODE_ENV: &str = "BOARD_NOTICE_SIGKILL_MODE";
const MODE_PRE_CLAIM: &str = "pre-claim";
const MODE_POST_CLAIM: &str = "post-claim";
const PRE_CLAIM_READY_MARKER: &str = "BOARD_NOTICE_SIGKILL_PRE_CLAIM_READY";
const POST_CLAIM_WRITING_PREFIX: &str = "BOARD_NOTICE_SIGKILL_POST_CLAIM_WRITING:";
const ALPHA_BOARD: &str = "019f0000-0000-7000-8000-0000000000c1";
const BRAVO_CANARY_1: &str = "019f0000-0000-7000-8000-0000000000c2";
const BRAVO_CANARY_2: &str = "019f0000-0000-7000-8000-0000000000c3";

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
        let _ = std::io::stdout().flush();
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
            let _ = std::io::stdout().flush();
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
fn read_delivery_state_json_strictly_readonly(database: &Path, message_id: &str) -> String {
    let sql = format!(
        "PRAGMA query_only = ON; SELECT delivery_state_json FROM inbox_messages WHERE message_id = '{message_id}';"
    );
    let output = std::process::Command::new("sqlite3")
        .arg("-batch")
        .arg("-noheader")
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

#[tokio::test]
async fn sigkill_mid_uncommitted_claim_transaction_preserves_waiting_pre_image_on_readonly_reopen()
{
    // Arrange: seed a Waiting board notice in machine_local.sqlite.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![board_offer(ALPHA_BOARD, "alpha", &clock)],
    )
    .await;

    // Capture exact byte-for-byte pre-image before launching the writer.
    let expected_pre_image = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(
        expected_pre_image,
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"system"}"#
    );

    // Act: launch an owning SQLite writer holding an uncommitted BEGIN IMMEDIATE claim mutation
    // (after the dependent UPDATE, before COMMIT). `.bail on` + `changes()` proves the UPDATE
    // succeeded and modified exactly 1 row before the barrier emits.
    let mut writer = Command::new("sqlite3")
        .arg("-batch")
        .arg("-noheader")
        .arg(&database)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = writer.stdin.take().unwrap();
    let mut lines = BufReader::new(writer.stdout.take().unwrap()).lines();
    let uncommitted_sql = format!(
        ".bail on\n\
         BEGIN IMMEDIATE;\n\
         UPDATE inbox_messages SET delivery_state_json = \
         '{{\"family\":\"system\",\"decision\":\"accepted\",\"handoff\":{{\"kind\":\"boardNotice\",\"state\":{{\"kind\":\"writing\",\"attempt\":\"019f0000-0000-7000-8000-000000000099\"}}}}}}' \
         WHERE message_id = '{ALPHA_BOARD}';\n\
         SELECT 'PRE_CLAIM_TX_WRITTEN:' || changes();\n"
    );
    stdin.write_all(uncommitted_sql.as_bytes()).await.unwrap();
    stdin.flush().await.unwrap();
    let updated_rows = wait_for_marker(&mut lines, "PRE_CLAIM_TX_WRITTEN:").await;
    assert_eq!(
        updated_rows, "1",
        "uncommitted claim UPDATE must modify exactly 1 inbox row before SIGKILL"
    );

    writer.start_kill().unwrap();
    let status = writer.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "owning SQLite writer must terminate via OS SIGKILL, got {status}"
    );

    // Assert (strictly read-only reopen before any store open/migration/recovery): uncommitted
    // claim write rolled back byte-for-byte to the captured Waiting pre-image.
    let raw_state = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(
        raw_state, expected_pre_image,
        "strictly read-only reopen must match exact captured pre-image"
    );
}

#[tokio::test]
async fn sigkill_before_claim_commit_preserves_waiting_pre_image_on_first_reopen() {
    if let (Some(database), Some(mode)) = (
        std::env::var_os(CHILD_DB_ENV),
        std::env::var(CHILD_MODE_ENV).ok(),
    ) && mode == MODE_PRE_CLAIM
    {
        run_child_until_killed(Path::new(&database), true).await;
        return;
    }

    // Arrange: seed a Waiting board notice in machine_local.sqlite.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![board_offer(ALPHA_BOARD, "alpha", &clock)],
    )
    .await;

    let expected_pre_image = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(
        expected_pre_image,
        r#"{"decision":{"kind":"accepted"},"receipt":{"kind":"pending"},"handoff":{"kind":"pending"},"family":"system"}"#
    );

    // Act: launch real child custody process, wait until it enters the pass right before
    // committing the durable claim, and kill it with real OS SIGKILL.
    let (mut child, mut lines) = spawn_crash_child(
        "sigkill_before_claim_commit_preserves_waiting_pre_image_on_first_reopen",
        &database,
        MODE_PRE_CLAIM,
    );
    let _ = wait_for_marker(&mut lines, PRE_CLAIM_READY_MARKER).await;
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "child must terminate via OS SIGKILL, got {status}"
    );

    // Assert (strictly read-only reopen before any store open/migration/recovery): exact
    // byte-for-byte Waiting pre-image on disk.
    let raw_state = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    assert_eq!(
        raw_state, expected_pre_image,
        "SIGKILL before claim commit must preserve exact captured pre-image on read-only reopen"
    );

    // Act & Assert (post-crash restart): fresh custody hands the notice cleanly once.
    let restart_clock = before_first_mark();
    let port = ScriptedNoticePort::new([("alpha", vec![written(&restart_clock)])]);
    let running = start(custody_over(&database, &restart_clock, port.clone()).await);
    restart_clock.advance(TO_FIRST_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, ALPHA_BOARD).is_none()).await;
    let failures = stop(running).await;
    let offered = port.offered();

    assert_eq!(
        offered,
        [OfferedNotice {
            session: "alpha".to_owned(),
            text: board_text(1),
            board_notices: vec![ALPHA_BOARD.parse().unwrap()],
        }]
    );
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn sigkill_after_claim_commit_preserves_writing_image_and_suppresses_retry() {
    if let (Some(database), Some(mode)) = (
        std::env::var_os(CHILD_DB_ENV),
        std::env::var(CHILD_MODE_ENV).ok(),
    ) && mode == MODE_POST_CLAIM
    {
        run_child_until_killed(Path::new(&database), false).await;
        return;
    }

    // Arrange: seed a Waiting board notice in machine_local.sqlite.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    keep(
        &database,
        &clock,
        vec![board_offer(ALPHA_BOARD, "alpha", &clock)],
    )
    .await;

    // Act: launch real child custody process, wait until durable Writing { attempt } commits
    // and offer() starts, then kill it with real OS SIGKILL.
    let (mut child, mut lines) = spawn_crash_child(
        "sigkill_after_claim_commit_preserves_writing_image_and_suppresses_retry",
        &database,
        MODE_POST_CLAIM,
    );
    let attempt_text = wait_for_marker(&mut lines, POST_CLAIM_WRITING_PREFIX).await;
    let expected_attempt = NoticeAttemptId::try_from(attempt_text.clone()).unwrap();
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "child must terminate via OS SIGKILL, got {status}"
    );

    // Assert (strictly read-only reopen before any store open/migration/recovery): exact
    // durable Writing { attempt } claim image persisted on disk (exact JSON equality).
    let raw_state = read_delivery_state_json_strictly_readonly(&database, ALPHA_BOARD);
    let expected_writing_json = format!(
        r#"{{"decision":{{"kind":"accepted"}},"receipt":{{"kind":"pending"}},"handoff":{{"kind":"boardNotice","state":{{"kind":"writing","attempt":"{}"}}}},"family":"system"}}"#,
        String::from(expected_attempt)
    );
    assert_eq!(
        raw_state, expected_writing_json,
        "strictly read-only reopen must match exact durable Writing {{ attempt }} JSON image"
    );

    // Act & Assert (post-crash restart with two active canary marks): fresh custody runs
    // startup recovery settling ALPHA_BOARD to NotKnown, then executes two real subsequent
    // board-notice passes verified by handing BRAVO_CANARY_1 and BRAVO_CANARY_2; custody is
    // stopped and joined BEFORE sampling counters so every pass is guaranteed finished.
    let restart_clock = before_first_mark();
    keep(
        &database,
        &restart_clock,
        vec![board_offer(BRAVO_CANARY_1, "bravo", &restart_clock)],
    )
    .await;
    let port = ScriptedNoticePort::new([(
        "bravo",
        vec![written(&restart_clock), written(&restart_clock)],
    )]);
    let running = start(custody_over(&database, &restart_clock, port.clone()).await);
    let recovered = until_board_steps(&database, |steps| {
        step(steps, ALPHA_BOARD) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    // Mark 1: canary 1 is handed, proving the board pass scanned inbox_messages after recovery.
    restart_clock.advance(TO_FIRST_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, BRAVO_CANARY_1).is_none()).await;
    // Mark 2: canary 2 is kept and handed in a second full post-recovery pass.
    keep(
        &database,
        &restart_clock,
        vec![board_offer(BRAVO_CANARY_2, "bravo", &restart_clock)],
    )
    .await;
    restart_clock.advance(MINUTE).unwrap();
    let after_two_marks =
        until_board_steps(&database, |steps| step(steps, BRAVO_CANARY_2).is_none()).await;

    // Join custody cleanly BEFORE reading port counters so no in-flight pass remains.
    let failures = stop(running).await;
    let ready_order = port.ready_order();
    let offered = port.offered();

    assert_eq!(
        step(&recovered, ALPHA_BOARD),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(
        step(&after_two_marks, ALPHA_BOARD),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(
        ready_order,
        vec!["bravo", "bravo"],
        "recovered NotKnown notice must never be probed across subsequent completed passes"
    );
    assert_eq!(
        offered,
        [BRAVO_CANARY_1, BRAVO_CANARY_2].map(|id| OfferedNotice {
            session: "bravo".to_owned(),
            text: board_text(1),
            board_notices: vec![id.parse().unwrap()],
        }),
        "recovered NotKnown notice must suppress any second external write across subsequent passes"
    );
    assert!(failures.is_empty(), "{failures:?}");
}
