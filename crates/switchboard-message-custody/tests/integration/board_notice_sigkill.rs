//! Real OS `SIGKILL` crash-consistency proofs for durable Mac board-notice handover
//! (`notices/DEL-01`, V1 Case 3 / R1):
//!
//! - Cut A (pre-claim `SIGKILL`): killing the custody process before `commit_board_notice_handoffs`
//!   leaves the exact `BoardNoticeHandoff::Waiting` pre-image on the first read-only reopen before
//!   any recovery runs, and a restarted custody unit hands the notice cleanly once.
//! - Cut B (post-claim / mid-external-write `SIGKILL`): killing the custody process after durable
//!   `BoardNoticeHandoff::Writing { attempt }` commits and inside `offer()` preserves the exact
//!   `Writing { attempt }` claim image on the first reopen before recovery, and startup recovery
//!   settles it to `BoardNoticeHandoff::NotKnown` so no second external write ever occurs.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "Crash-consistency re-exec integration tests fail loudly on unexpected child/store state."
)]

use std::{
    io::Write as _, os::unix::process::ExitStatusExt as _, path::Path, process::Stdio, sync::Arc,
};

use switchboard_machine_core_store::{
    BoardNoticeHandoff, InboxStore, MachineLocalStore, NoticeAttemptId,
};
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

async fn read_handoffs_before_recovery(database: &Path) -> Vec<(String, BoardNoticeHandoff)> {
    let mut store = InboxStore::new(MachineLocalStore::open(database).await.unwrap());
    let scan = store.scan_board_notice_handoffs().await.unwrap();
    assert!(
        scan.corrupt_rows.is_empty(),
        "unexpected corrupt rows on reopen: {:?}",
        scan.corrupt_rows
    );
    scan.healthy
        .into_iter()
        .map(|row| (row.message_id.as_str().to_owned(), row.handoff))
        .collect()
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

    // Assert (pre-recovery reopen): first reopen before any recovery runs sees exact Waiting
    // pre-image.
    let reopened = read_handoffs_before_recovery(&database).await;
    assert_eq!(
        step(&reopened, ALPHA_BOARD),
        Some(BoardNoticeHandoff::Waiting),
        "SIGKILL before claim commit must preserve Waiting pre-image: {reopened:?}"
    );

    // Act & Assert (post-crash restart): fresh custody hands the notice cleanly once.
    let restart_clock = before_first_mark();
    let port = ScriptedNoticePort::new([("alpha", vec![written(&restart_clock)])]);
    let running = start(custody_over(&database, &restart_clock, port.clone()).await);
    restart_clock.advance(TO_FIRST_MARK).unwrap();
    until_board_steps(&database, |steps| step(steps, ALPHA_BOARD).is_none()).await;
    let offered = port.offered();
    let failures = stop(running).await;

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
    let expected_attempt = NoticeAttemptId::try_from(attempt_text).unwrap();
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(9),
        "child must terminate via OS SIGKILL, got {status}"
    );

    // Assert (pre-recovery reopen): first reopen before any recovery runs sees the exact durable
    // Writing { attempt } claim image written before SIGKILL.
    let reopened = read_handoffs_before_recovery(&database).await;
    assert_eq!(
        step(&reopened, ALPHA_BOARD),
        Some(BoardNoticeHandoff::Writing {
            attempt: expected_attempt,
        }),
        "SIGKILL after claim commit must preserve durable Writing {{ attempt }} image: {reopened:?}"
    );

    // Act & Assert (post-crash restart): fresh custody runs startup recovery, settles the row to
    // NotKnown, and never offers a second external write across subsequent marks.
    let restart_clock = before_first_mark();
    let port = ScriptedNoticePort::new([]);
    let running = start(custody_over(&database, &restart_clock, port.clone()).await);
    let recovered = until_board_steps(&database, |steps| {
        step(steps, ALPHA_BOARD) == Some(BoardNoticeHandoff::NotKnown)
    })
    .await;
    restart_clock.advance(TO_FIRST_MARK).unwrap();
    restart_clock.advance(MINUTE).unwrap();
    tokio::task::yield_now().await;
    let offered = port.offered();
    let ready_calls = port.ready_calls();
    let failures = stop(running).await;

    assert_eq!(
        step(&recovered, ALPHA_BOARD),
        Some(BoardNoticeHandoff::NotKnown)
    );
    assert_eq!(
        ready_calls, 0,
        "recovered NotKnown notice must not be probed"
    );
    assert!(
        offered.is_empty(),
        "recovered NotKnown notice must suppress any second external write: {offered:?}"
    );
    assert!(failures.is_empty(), "{failures:?}");
}
