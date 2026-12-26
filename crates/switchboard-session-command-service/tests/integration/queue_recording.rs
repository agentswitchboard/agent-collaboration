//! D41 through the same turn-end tracker that owns the recording listener in the Host.
use super::{enqueue, stop};
use crate::support::command_rig::{Rig, TestSession, turn, workspace};
use sqlx::Connection as _;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use switchboard_session_command_service::{TurnEndWatches, turn_end_channel};
use switchboard_session_events::{
    BUSY_RECOVERY_PROBE_INTERVAL, RecordingBehindReason, RecordingHealth, SessionLogCommitFailure,
};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogFaultPoint, SessionLogStore, WaitingState,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(super) struct Watches {
    sender: TurnEndWatches,
    tasks: TaskTracker,
    shutdown: CancellationToken,
}

impl Watches {
    pub(super) fn start(rig: &Rig) -> Self {
        let (sender, requests) = turn_end_channel();
        let shutdown = CancellationToken::new();
        let tasks = TaskTracker::new();
        tasks.spawn(requests.run(
            rig.service.clone(),
            rig.writer.clone(),
            shutdown.clone(),
            tasks.clone(),
        ));
        Self {
            sender,
            tasks,
            shutdown,
        }
    }

    pub(super) async fn close(self) {
        self.shutdown.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }
}

impl Drop for Watches {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

pub(super) async fn save_title(
    rig: &Rig,
    session: &TestSession,
) -> Result<(), SessionLogCommitFailure> {
    let event = rig.writer.new_event(SessionLogEventPayload::TitleChanged {
        title: "saved".to_owned(),
    });
    rig.writer
        .commit_events(session.key.clone(), None, vec![event])
        .await
        .map(|_| ())
}

/// One save fails while another connection holds the file. Nothing has saved since, so the
/// log still reads as behind although it could save again.
pub(super) async fn fall_behind(rig: &Rig, session: &TestSession) {
    let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("log");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut db)
        .await
        .expect("lock");
    assert_eq!(
        save_title(rig, session).await,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    sqlx::query("ROLLBACK")
        .execute(&mut db)
        .await
        .expect("unlock");
    db.close().await.expect("close");
    assert!(rig.writer.recording_health(&session.key).is_behind());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recovery {
    Run,
    Stop,
    Unloaded,
    Shutdown,
}

async fn after_busy(recovery: Recovery) {
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("busy-file", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let first = enqueue(&rig, &session, "first").await;
    let second = enqueue(&rig, &session, "second").await;
    if recovery == Recovery::Stop {
        stop(&rig, &session).await;
    }
    let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("log");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut db)
        .await
        .expect("lock");
    assert_eq!(
        save_title(&rig, &session).await,
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    if recovery == Recovery::Unloaded {
        rig.agent.set_loaded(false);
    }
    let watches = if recovery == Recovery::Shutdown {
        watches.close().await;
        None
    } else {
        Some(watches)
    };
    sqlx::query("ROLLBACK")
        .execute(&mut db)
        .await
        .expect("unlock");
    db.close().await.expect("close");
    // Only the writer's own probe can make progress. No command or turn notification.
    for _ in 0..2_000 {
        rig.clock
            .advance(BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance");
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        if rig.writer.recording_health(&session.key) == RecordingHealth::Current {
            let waiting = rig.waiting(&session).await;
            if recovery == Recovery::Shutdown
                || rig.agent.prompt_calls_for(&first) > 0
                || waiting
                    .iter()
                    .any(|entry| entry.state == WaitingState::Paused)
            {
                break;
            }
        }
    }
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Current
    );
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    if recovery == Recovery::Run {
        assert_eq!(rig.agent.prompt_calls_for(&first), 1);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&first), 1);
        assert_eq!(rig.agent.prompt_calls_for(&second), 1);
    } else {
        let expected = if recovery == Recovery::Shutdown {
            WaitingState::Queued
        } else {
            WaitingState::Paused
        };
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting.len(), 2);
        assert!(waiting.iter().all(|entry| entry.state == expected));
        assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    }
    if let Some(watches) = watches {
        watches.close().await;
    }
}

#[tokio::test]
async fn writer_probe_resumes_the_queue_without_another_command() {
    after_busy(Recovery::Run).await
}
#[tokio::test]
async fn writer_probe_pays_the_stop_pause_before_dispatch() {
    after_busy(Recovery::Stop).await
}
#[tokio::test]
async fn writer_probe_parks_a_session_that_died_while_waiting() {
    after_busy(Recovery::Unloaded).await
}
#[tokio::test]
async fn shutdown_ends_the_wait_for_recording() {
    after_busy(Recovery::Shutdown).await
}

#[derive(Default)]
struct CountTries(std::sync::atomic::AtomicUsize);
impl switchboard_session_command_service::CommandStepProbe for CountTries {
    fn reached(&self, step: switchboard_session_command_service::CommandStep) {
        if step == switchboard_session_command_service::CommandStep::PromptBodyRead {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

#[tokio::test]
async fn only_a_success_of_its_own_session_retries_a_persistently_failed_claim() {
    use std::sync::atomic::Ordering;
    let tries = Arc::new(CountTries::default());
    let rig = Rig::open_with_steps(tries.clone()).await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("held", Some(&workspace(1))).await;
    let other = rig.add_session("other", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "only once").await;
    super::alter_log(&rig, super::FAIL_CLAIM).await;
    rig.end_turn(&session).await;
    assert_eq!(tries.0.load(Ordering::SeqCst), 1);
    let mut expected = 1;
    for minute in 1..=60 {
        rig.clock
            .advance(std::time::Duration::from_secs(60))
            .expect("minute");
        save_title(&rig, &other).await.expect("healthy save");
        if minute % 10 == 0 {
            save_title(&rig, &session).await.expect("own save");
            expected += 1;
            for _ in 0..10_000 {
                if tries.0.load(Ordering::SeqCst) >= expected {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }
        // A status read takes the same owner lock, after any retry that read the body.
        let _ = rig
            .outcome(
                &crate::support::command_rig::driver(
                    crate::support::command_rig::person(1),
                    &workspace(1),
                ),
                &session,
                &id,
            )
            .await;
        assert_eq!(tries.0.load(Ordering::SeqCst), expected, "minute {minute}");
    }
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    watches.close().await;
}

/// The writer publishes progress before it answers a save. Inspect it once
/// before starting the listener so a missing wake fails at the save boundary.
pub(super) async fn pending_wakes(rig: &Rig) -> Vec<switchboard_session_log::SessionLogKey> {
    tokio::select! {
        biased;
        ready = rig.writer.recording_wakes() => ready,
        () = std::future::ready(()) => Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_sessions_stalled_save_releases_the_waiting_queue_when_it_finishes() {
    cross_session_save(Duration::from_millis(251), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_sessions_on_time_save_does_not_block_or_retry_the_queue() {
    cross_session_save(Duration::from_millis(250), false).await;
}

async fn cross_session_save(elapsed: Duration, stalled: bool) {
    let folder = Arc::new(tempfile::tempdir().expect("log folder"));
    let (entered, at_commit) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    type CommitGate = (tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>);
    let gate = Arc::new(Mutex::new(None::<CommitGate>));
    let probe = gate.clone();
    let store = SessionLogStore::open(
        &folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
    )
    .await
    .expect("store")
    .with_probe(Box::new(move |point| {
        if point == SessionLogFaultPoint::BeforeCommit
            && let Some((entered, resume)) = probe.lock().expect("gate").take()
        {
            let _ = entered.send(());
            let _ = resume.recv();
        }
    }));
    let rig = Rig::open_on_store(folder, store).await;
    let session = rig.add_session("waiting", Some(&workspace(1))).await;
    let other = rig.add_session("saving", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let first = enqueue(&rig, &session, "first").await;
    let second = enqueue(&rig, &session, "second").await;
    *gate.lock().expect("gate") = Some((entered, resume));
    let mut save = std::pin::pin!(save_title(&rig, &other));
    tokio::select! {
        result = &mut save => panic!("save ended before the probe: {result:?}"),
        reached = at_commit => reached.expect("other session reached commit"),
    }
    rig.clock.advance(elapsed).expect("advance");
    // Both cases observe the ending. Only the on-time save permits the
    // subsequent dispatch read before the other session finishes saving.
    let ending = rig.agent.hold_next_live_state();
    let mut end = std::pin::pin!(rig.end_turn(&session));
    tokio::select! {
        _ = &mut end => panic!("turn end skipped the cancellation check"),
        () = ending.arrived() => {}
    }
    let live = rig.agent.hold_next_live_state();
    ending.release();
    if stalled {
        assert_eq!(
            rig.writer.recording_health(&session.key),
            RecordingHealth::Behind(RecordingBehindReason::Stalled)
        );
        (&mut end).await;
        assert!(!live.is_held());
    } else {
        assert_eq!(
            rig.writer.recording_health(&session.key),
            RecordingHealth::Current
        );
        tokio::select! {
            _ = &mut end => panic!("dispatch skipped the live check"),
            () = live.arrived() => {}
        }
    }
    assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    release.send(()).expect("release commit");
    save.await.expect("other session saved");
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Current
    );
    let expected = if stalled {
        std::slice::from_ref(&session.key)
    } else {
        &[]
    };
    assert_eq!(pending_wakes(&rig).await, expected);
    let watches = Watches::start(&rig);
    live.arrived().await;
    live.release();
    if !stalled {
        end.await;
    }
    while rig.agent.running().is_none() {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    rig.end_turn(&session).await;
    watches.close().await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 1);
    assert!(rig.waiting(&session).await.is_empty());
}

#[tokio::test]
async fn a_failed_receipt_read_resumes_after_the_sessions_next_save() {
    let rig = Rig::open().await;
    let session = rig.add_session("receipt", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let first = enqueue(&rig, &session, "first").await;
    let before = rig.waiting(&session).await;
    super::alter_log(
        &rig,
        "ALTER TABLE session_command_receipts RENAME COLUMN sender_person_id TO hidden_sender",
    )
    .await;
    assert!(
        rig.writer
            .receipt(&session.key, first.as_str())
            .await
            .is_err()
    );
    rig.end_turn(&session).await;
    assert_eq!(rig.waiting(&session).await, before);
    assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    super::alter_log(
        &rig,
        "ALTER TABLE session_command_receipts RENAME COLUMN hidden_sender TO sender_person_id",
    )
    .await;
    save_title(&rig, &session).await.expect("session recovered");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let watches = Watches::start(&rig);
    while rig.agent.running().is_none() {
        tokio::task::yield_now().await;
    }
    rig.end_turn(&session).await;
    watches.close().await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_for(&first).expect("sent").text, "first");
    assert!(rig.waiting(&session).await.is_empty());
}

struct HeldStep {
    step: switchboard_session_command_service::CommandStep,
    reached: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    resume: Mutex<mpsc::Receiver<()>>,
}

impl switchboard_session_command_service::CommandStepProbe for HeldStep {
    fn reached(&self, step: switchboard_session_command_service::CommandStep) {
        if step == self.step
            && let Some(signal) = self.reached.lock().expect("signal").take()
        {
            let _ = signal.send(());
            let _ = self.resume.lock().expect("resume").recv();
        }
    }
}

async fn recovery_before_return(fail: &'static str, repair: &'static str, stopping: bool) {
    let (signal, failed) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    let rig = Rig::open_with_steps(Arc::new(HeldStep {
        step: switchboard_session_command_service::CommandStep::QueueRecordingFailed,
        reached: Mutex::new(Some(signal)),
        resume: Mutex::new(resume),
    }))
    .await;
    let session = rig.add_session("early-repair", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "preserve").await;
    if stopping {
        stop(&rig, &session).await;
    }
    super::alter_log(&rig, fail).await;
    let service = rig.service.clone();
    let key = session.key.clone();
    let ended = rig.agent.end_turn().expect("turn");
    let mut pass = tokio::spawn(async move { service.turn_ended(&key, &ended).await });
    tokio::select! {
        result = &mut pass => panic!("pass missed fault {result:?}"),
        signal = failed => signal.expect("failure observed"),
    }
    super::alter_log(&rig, repair).await;
    save_title(&rig, &session)
        .await
        .expect("recording already restored");
    release.send(()).expect("release");
    pass.await.expect("owner returned");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let watches = Watches::start(&rig);
    for _ in 0..1000 {
        if rig
            .waiting(&session)
            .await
            .iter()
            .all(|entry| entry.state == WaitingState::Paused)
        {
            break;
        }
    }
    watches.close().await;
    let remaining = rig.waiting(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), usize::from(!stopping));
    if stopping {
        assert!(
            matches!(remaining.as_slice(), [entry] if entry.state == WaitingState::Paused && entry.version == 2)
        );
    } else {
        assert!(remaining.is_empty());
        assert_eq!(
            rig.agent.prompt_for(&id).expect("delivery").text,
            "preserve"
        );
    }
    assert!(pending_wakes(&rig).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn early_recovery_wakes_a_failed_claim() {
    recovery_before_return(super::FAIL_CLAIM, super::REPAIR_CLAIM, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn early_recovery_wakes_an_owed_pause() {
    recovery_before_return(super::FAIL_PAUSE, super::REPAIR_PAUSE, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn early_recovery_wakes_a_failed_list_read() {
    recovery_before_return(
        "ALTER TABLE session_waiting_prompts RENAME COLUMN queue_order TO hidden_order",
        "ALTER TABLE session_waiting_prompts RENAME COLUMN hidden_order TO queue_order",
        false,
    )
    .await;
}

#[tokio::test]
async fn recording_wake_before_outside_stop_event_parks_the_queue() {
    let rig = Rig::open().await;
    let session = rig.add_session("wake-first", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("outside"));
    let id = enqueue(&rig, &session, "wait").await;
    fall_behind(&rig, &session).await;
    rig.service.dispatch_waiting(&session.key).await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside");
    save_title(&rig, &session).await.expect("repaired");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let watches = Watches::start(&rig);
    for _ in 0..1000 {
        if rig
            .waiting(&session)
            .await
            .iter()
            .all(|entry| entry.state == WaitingState::Paused)
        {
            break;
        }
    }
    watches.close().await;
    let held = rig.waiting(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(matches!(held.as_slice(), [e] if e.state == WaitingState::Paused && e.version == 2));
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.waiting(&session).await, held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn turn_ending_while_the_watch_checks_for_a_log_runs_the_next_prompt() {
    let (signal, subscribed) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    let rig = Rig::open_with_steps(Arc::new(HeldStep {
        step: switchboard_session_command_service::CommandStep::TurnEndSubscribed,
        reached: Mutex::new(Some(signal)),
        resume: Mutex::new(resume),
    }))
    .await;
    let session = rig.add_session("watch", Some(&workspace(1))).await;
    let busy = turn("busy");
    rig.agent.begin_turn(busy.clone());
    let started = rig
        .writer
        .new_event(SessionLogEventPayload::TurnStarted { turn_id: busy });
    rig.writer
        .commit_events(session.key.clone(), None, vec![started])
        .await
        .expect("start");
    let first = enqueue(&rig, &session, "first").await;
    let second = enqueue(&rig, &session, "second").await;
    let watches = Watches::start(&rig);
    watches.sender.watch(&session.key);
    subscribed.await.expect("watch subscribed");
    let ended = rig.agent.end_turn().expect("busy turn");
    let end = rig.writer.new_event(SessionLogEventPayload::TurnEnded {
        turn_id: ended.clone(),
        outcome: switchboard_session_log::TurnEndOutcome::Ended,
    });
    rig.writer
        .commit_events(session.key.clone(), None, vec![end])
        .await
        .expect("end");
    assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    release.send(()).expect("allow head read");
    for _ in 0..1000 {
        if rig.waiting(&session).await.len() == 1 {
            break;
        }
    }
    watches.close().await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(),[row] if row.request_id.as_str()==second.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_after_an_unseen_close_wakes_the_same_dispatch_pass() {
    use switchboard_session_command_service::{
        CommandAgentPort, CommandStep, ControlOutcome, SessionControl,
    };

    let (signal, paused) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    let rig = Rig::open_with_steps(Arc::new(HeldStep {
        step: CommandStep::QueueChangeFlushed,
        reached: Mutex::new(Some(signal)),
        resume: Mutex::new(resume),
    }))
    .await;
    let session = rig
        .add_session("recovered-close", Some(&workspace(1)))
        .await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "stay paused").await;
    for change in [SessionControl::Close, SessionControl::Reopen] {
        assert_eq!(
            rig.agent.save_control(&session.key, change).await,
            ControlOutcome::Saved
        );
    }
    rig.agent.set_loaded(true);
    let service = rig.service.clone();
    let key = session.key.clone();
    let mut pass = tokio::spawn(async move { service.dispatch_waiting(&key).await });
    tokio::select! {
        result = &mut pass => panic!("missed closure pause {result:?}"),
        reached = paused => reached.expect("closure pause committed"),
    }
    let before = rig.waiting(&session).await;
    assert!(
        matches!(before.as_slice(), [entry] if entry.state == WaitingState::Paused && entry.version == 2)
    );
    fall_behind(&rig, &session).await;
    release.send(()).expect("finish the pass");
    pass.await.expect("dispatch returned");

    save_title(&rig, &session).await.expect("recovered");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let next_read = rig.agent.hold_next_live_state();
    let watches = Watches::start(&rig);
    next_read.arrived().await;
    next_read.release();
    watches.close().await;
    assert_eq!(rig.waiting(&session).await, before);
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(pending_wakes(&rig).await.is_empty());
}

#[tokio::test]
async fn a_directory_commit_settles_a_pending_ending_without_a_log_write() {
    use switchboard_session_payloads::CommandRefusalCode as Code;
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("settling", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "keep").await;
    rig.agent.refuse_new_work(Code::RecordingBehind);
    let head = rig.newest(&session).await;
    rig.end_turn(&session).await;
    assert_eq!(head, rig.newest(&session).await);
    rig.agent.refuse_new_work(Code::SessionEnded);
    rig.directory.record_changed();
    while !rig.waiting(&session).await.is_empty() {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt")
            .refusal,
        Some(Code::SessionEnded)
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    watches.close().await;
}

#[tokio::test]
async fn a_body_read_failure_retries_on_the_live_listener() {
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("unreadable", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let sender =
        crate::support::command_rig::driver(crate::support::command_rig::person(1), &workspace(1));
    let body = super::two_kib_body(7);
    let (id, _) = super::stage(&rig, &sender, &session, &body).await;
    super::alter_log(
        &rig,
        "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO hidden_size",
    )
    .await;
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    let head = rig.newest(&session).await;
    for _ in 0..4 {
        rig.clock
            .advance(BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("probe while unreadable");
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(rig.newest(&session).await, head);
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        assert_eq!(
            rig.waiting(&session)
                .await
                .first()
                .expect("waiting")
                .hold_reason,
            None
        );
    }
    super::alter_log(
        &rig,
        "ALTER TABLE session_body_blobs RENAME COLUMN hidden_size TO full_bytes",
    )
    .await;
    for _ in 0..2000 {
        rig.clock
            .advance(BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance");
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        if rig.agent.running().is_some() {
            break;
        }
    }
    assert_eq!(rig.agent.prompt_for(&id).expect("delivered").text, body);
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    watches.close().await;
}
