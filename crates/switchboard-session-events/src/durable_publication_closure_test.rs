//! R3 closure regression tests (`S1`, `S2`, `S3`, and `R48` coalesced-replay age continuity):
//! 1. `S1`: Aborting an in-flight caller does not cancel log refusal rollback or a surviving
//!    coalesced sibling; the detached queue driver finishes both and leaves the writer idle.
//! 2. `S2`: Same-batch update + finish and same-batch open + turn-end emit live text strictly
//!    before `Saved(ItemFinished)` / `PartClosed`.
//! 3. `S3`: A replacing rebase while a turn is running carries `active_turn_id`, so a brand-new
//!    draft opened after the rebase is interrupted at its exact ID/place on `TurnEnded(Lost)`.
//! 4. `R48`: Coalesced log refusal replay preserves each commit's original publication timestamp
//!    with zero uncounted gap while blocked on history locks or a registration lookup.

use std::{
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use message_board::SessionRef;
use router_clock::{ManualClock, RuntimeClock};
use session_event_model::{ItemFamily, SessionState};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogFaultPoint, SessionLogKey, SessionLogStore, TurnEndOutcome,
};
use switchboard_session_payloads::{AssistantBody, ItemBody};

use tokio_util::sync::CancellationToken;

use super::{
    baseline, ended, fixed_v7,
    recovery::{completed, drafted, finished, named, reply, saved_payload_kinds},
    started,
};
use crate::{
    DurablePublicationOutcome, DurablePublisher, NewTurnAdmission, ProviderSessionEventHub,
    RecordingBehindReason, RecordingBudget, SessionLiveChange, SessionLogWriter,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
        HubSessionInbox, InboxAppliedState,
    },
    session_log_key,
};

type FaultGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

pub(super) struct ClosureFixture {
    _root: tempfile::TempDir,
    pub(super) clock: Arc<ManualClock>,
    pub(super) scope_lookup: Arc<crate::registration_scope_test::GateableRegistrationScopeLookup>,
    pub(super) hub: Arc<ProviderSessionEventHub>,
    pub(super) session: SessionRef,
    pub(super) inbox: HubSessionInbox,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) publisher: DurablePublisher,
    pub(super) key: SessionLogKey,
    pub(super) incarnation: uuid::Uuid,
    pub(super) group_begun_count: Arc<AtomicUsize>,
    inbox_task: tokio::task::JoinHandle<()>,
    gate: Arc<Mutex<Option<FaultGate>>>,
    stop: CancellationToken,
    writer_thread: Option<std::thread::JoinHandle<()>>,
}

impl ClosureFixture {
    pub(super) async fn new(seed: u64) -> Self {
        Self::build(seed, false).await
    }

    pub(super) async fn with_isolated_writer(seed: u64) -> Self {
        Self::build(seed, true).await
    }

    async fn build(seed: u64, isolate_writer: bool) -> Self {
        let root = tempfile::tempdir().expect("tempdir");

        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let runtime_clock: Arc<dyn RuntimeClock> = Arc::clone(&clock) as Arc<dyn RuntimeClock>;
        let group_begun_count = Arc::new(AtomicUsize::new(0));
        let gate: Arc<Mutex<Option<FaultGate>>> = Arc::new(Mutex::new(None));
        let probe_count = Arc::clone(&group_begun_count);
        let probe_gate = Arc::clone(&gate);
        let log_store = SessionLogStore::open(
            &root
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        )
        .await
        .expect("session log")
        .with_probe(Box::new(move |point| {
            if point == SessionLogFaultPoint::GroupBegun {
                probe_count.fetch_add(1, Ordering::SeqCst);
                let armed = probe_gate.lock().expect("gate").take();
                if let Some((entered, release)) = armed {
                    let _ = entered.send(());
                    let _ = release.recv();
                }
            }
        }));
        let (writer, writer_task) = SessionLogWriter::with_store(
            log_store,
            Arc::clone(&runtime_clock),
            RecordingBudget::default(),
        );
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        let writer_thread = if isolate_writer {
            let writer_stop = stop.clone();
            Some(std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("writer runtime");
                rt.block_on(writer_task.run(writer_stop));
            }))
        } else {
            tokio::spawn(writer_task.run(stop.clone()));
            None
        };
        let scope_lookup =
            Arc::new(crate::registration_scope_test::GateableRegistrationScopeLookup::default());
        let hub = Arc::new(
            ProviderSessionEventHub::new(runtime_clock, scope_lookup.clone())
                .with_session_log(Arc::clone(&writer)),
        );
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": fixed_v7(seed), "endpointId": "claude-local"},
            "sessionId": fixed_v7(seed + 1),
        }))
        .expect("session");
        let (inbox, inbox_task) =
            hub.owner_inbox(session.clone(), NonZeroUsize::new(16).expect("cap"));
        let incarnation = fixed_v7(seed + 2);
        inbox.install_incarnation(None, incarnation).expect("owner");
        let inbox_task = tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
        let key = session_log_key(&session);
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
        Self {
            _root: root,
            clock,
            scope_lookup,
            hub,
            session,
            inbox,
            writer,
            publisher,
            key,
            incarnation,
            group_begun_count,
            inbox_task,
            gate,
            stop,
            writer_thread,
        }
    }

    pub(super) fn stamp(&self, sequence: u64) -> HubPublicationStamp {
        HubPublicationStamp {
            incarnation: self.incarnation,
            sequence,
        }
    }

    pub(super) async fn rebase_and_start(&self, turn: &str) {
        assert_eq!(
            self.publisher
                .publish_rebase(self.stamp(1), baseline())
                .await,
            DurablePublicationOutcome::Shown
        );
        self.commit_applied(2, vec![started(turn)]).await;
    }

    pub(super) async fn commit_applied(&self, seq: u64, facts: Vec<HubPublicationFact>) {
        assert_eq!(
            self.publisher
                .publish_commit(self.stamp(seq), facts, 0)
                .await,
            DurablePublicationOutcome::Shown
        );
    }

    pub(super) async fn assert_idle_no_open_parts(&self) {
        let cut = self
            .writer
            .capture_head_and_subscribe(&self.key)
            .await
            .expect("cut")
            .expect("history");
        assert!(cut.open_parts.is_empty(), "open parts must be empty");
        assert!(self.writer.is_idle(), "writer must return to idle");
    }

    pub(super) fn arm_group_begun(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().expect("gate") = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    pub(super) async fn read_events(&self) -> Vec<switchboard_session_log::StoredSessionLogEvent> {
        let head = self
            .writer
            .head(&self.key)
            .await
            .expect("head")
            .expect("history");
        self.writer
            .events_after(&head.history_id, 0, 100)
            .await
            .expect("events")
    }
}

impl Drop for ClosureFixture {
    fn drop(&mut self) {
        *self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.stop.cancel();
        if let Some(handle) = self.writer_thread.take() {
            let _ = handle.join();
        }
    }
}

pub(super) async fn wait_gate(rx: std::sync::mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || rx.recv())
        .await
        .expect("gate task")
        .expect("gate entered");
}

#[tokio::test(flavor = "current_thread")]
async fn same_queue_reopened_inbox_keeps_the_waiting_answer_on_its_original_turn() {
    let mut fixture = ClosureFixture::new(310).await;
    fixture.rebase_and_start("turn-1").await;
    let history = fixture
        .hub
        .hold_history_for_test(fixture.session.clone())
        .await;
    // Hold the old save just before its history lock. An independent rebase
    // could otherwise happen to queue second on the mutex and hide the bug.
    let lookup = fixture.scope_lookup.hold_lookup().await;
    let message = named(ItemFamily::AgentMessage, "last-answer");
    let save = fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![
            drafted(&message, reply("before replacement")),
            completed(&message),
        ],
        0,
    );
    assert_eq!(fixture.publisher.saves().status().unsaved, 1);
    fixture.inbox_task.abort();
    assert!((&mut fixture.inbox_task).await.unwrap_err().is_cancelled());
    assert_eq!(
        fixture.inbox.applied_state(fixture.incarnation),
        InboxAppliedState::Closed
    );

    let (inbox, worker) = fixture
        .hub
        .owner_inbox(fixture.session.clone(), NonZeroUsize::MIN);
    let incarnation = fixed_v7(313);
    inbox.install_incarnation(None, incarnation).unwrap();
    tokio::spawn(
        worker
            .expect("replacement worker")
            .run(fixture.stop.clone()),
    );
    let next = DurablePublisher::for_hub_session(&fixture.hub, &fixture.session, inbox.clone());
    let stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };
    let rebase = next.publish_rebase(stamp(1), baseline());
    assert_eq!(next.saves().status().unsaved, 1);
    assert_eq!(fixture.read_events().await.len(), 1);
    drop(lookup);
    drop(history);

    let (old, rebased) = super::within_steps("reopen behind the answer", async {
        tokio::join!(save, rebase)
    })
    .await;
    assert_eq!(old, DurablePublicationOutcome::NotShown);
    assert_eq!(rebased, DurablePublicationOutcome::Shown);
    let events = fixture.read_events().await;
    let [start, answer] = events.as_slice() else {
        panic!("expected the old turn and its answer: {events:?}");
    };
    let SessionLogEventPayload::TurnStarted { turn_id } = &start.record.payload else {
        panic!("missing turn start");
    };
    assert_eq!(turn_id.as_str(), "turn-1");
    let SessionLogEventPayload::ItemFinished { item } = &answer.record.payload else {
        panic!("missing finished answer");
    };
    assert!(matches!(&item.body, ItemBody::Assistant {
        body: AssistantBody::Message { text }, ..
    } if text.text() == "before replacement"));
    assert_eq!(
        item.turn.as_ref(),
        Some(turn_id),
        "the successor cleared the waiting answer's turn"
    );
    assert!(matches!(
        inbox.applied_state(incarnation),
        InboxAppliedState::Live {
            last_applied_stamp: Some(1),
            durable_coverage: Some(2),
            ..
        }
    ));
    assert_eq!(
        next.publish_commit(stamp(2), vec![finished("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let complete = fixture.read_events().await;
    assert_eq!(complete.len(), 3);
    assert_eq!(&complete[..2], events.as_slice());
    assert!(
        matches!(&complete[2].record.payload, SessionLogEventPayload::TurnEnded {
        turn_id: ended, outcome: TurnEndOutcome::Ended
    } if ended == turn_id)
    );
    assert_eq!(next.saves().status(), Default::default());
    assert_eq!(fixture.publisher.saves().status(), Default::default());
}

#[tokio::test(flavor = "current_thread")]
async fn same_queue_first_inboxes_of_distinct_sessions_save_independently() {
    let fixture = ClosureFixture::new(320).await;
    fixture.rebase_and_start("turn-1").await;
    let history = fixture
        .hub
        .hold_history_for_test(fixture.session.clone())
        .await;
    let blocked = fixture
        .publisher
        .publish_commit(fixture.stamp(3), vec![finished("turn-1")], 0);

    let mut other = fixture.session.clone();
    other.session_id = fixed_v7(323).to_string().try_into().unwrap();
    let (inbox, worker) = fixture.hub.owner_inbox(other.clone(), NonZeroUsize::MIN);
    let incarnation = fixed_v7(324);
    inbox.install_incarnation(None, incarnation).unwrap();
    tokio::spawn(
        worker
            .expect("other session worker")
            .run(fixture.stop.clone()),
    );
    let publisher = DurablePublisher::for_hub_session(&fixture.hub, &other, inbox);
    let stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };
    super::within_steps("another session saves while history stays held", async {
        assert_eq!(
            publisher.publish_rebase(stamp(1), baseline()).await,
            DurablePublicationOutcome::Shown
        );
        assert_eq!(
            publisher
                .publish_commit(stamp(2), vec![started("other-turn")], 0)
                .await,
            DurablePublicationOutcome::Shown
        );
    })
    .await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, publisher.session_key()).await,
        ["turnStarted"]
    );
    assert_eq!(publisher.saves().status(), Default::default());
    assert_eq!(fixture.publisher.saves().status().unsaved, 1);
    assert_eq!(fixture.read_events().await.len(), 1);
    drop(history);
    assert_eq!(blocked.await, DurablePublicationOutcome::Shown);
    assert_eq!(fixture.publisher.saves().status(), Default::default());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_caller_cancellation_preserves_rollback_and_surviving_coalesced_callers() {
    // Part 1: cancelling the caller of a refused batch still rolls back `log_record`, so
    // the next queued turn-end closes the open reply cleanly before `TurnEnded`.
    let part1 = ClosureFixture::new(100).await;
    part1.rebase_and_start("turn-1").await;
    let reply_a = named(ItemFamily::AgentMessage, "msg-s1-rollback");
    part1
        .commit_applied(3, vec![drafted(&reply_a, reply("open"))])
        .await;

    let (entered_a, release_a) = part1.arm_group_begun();
    let task_a = tokio::spawn(part1.publisher.publish_commit(
        part1.stamp(4),
        vec![completed(&reply_a), finished("wrong-turn")],
        0,
    ));
    wait_gate(entered_a).await;

    let fut_b = part1
        .publisher
        .publish_commit(part1.stamp(5), vec![finished("turn-1")], 0);
    task_a.abort();
    assert!(task_a.await.expect_err("task A cancelled").is_cancelled());
    release_a.send(()).expect("release A");

    assert_eq!(fut_b.await, DurablePublicationOutcome::NotShown);
    assert_eq!(part1.publisher.saves().status().lost, 1);
    assert_eq!(
        saved_payload_kinds(&part1.writer, &part1.key).await,
        ["turnStarted", "itemOpened", "itemFinished", "turnEnded"],
        "A's rollback must run despite caller cancellation so B closes the open reply"
    );
    part1.assert_idle_no_open_parts().await;

    // Part 2: aborting the first caller of a coalesced `[C1, C2]` save must not abort the save
    // or strand the surviving sibling `C2`.
    let part2 = ClosureFixture::new(110).await;
    part2.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = part2.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-s1-m0");
    let m1 = named(ItemFamily::AgentMessage, "msg-s1-m1");
    let m2 = named(ItemFamily::AgentMessage, "msg-s1-m2");
    let task_0 = tokio::spawn(part2.publisher.publish_commit(
        part2.stamp(3),
        vec![drafted(&m0, reply("zero"))],
        0,
    ));
    wait_gate(entered_0).await;

    let count_before_coalesced = part2.group_begun_count.load(Ordering::SeqCst);
    let task_c1 = tokio::spawn(part2.publisher.publish_commit(
        part2.stamp(4),
        vec![drafted(&m1, reply("one"))],
        0,
    ));
    let task_c2 = tokio::spawn(part2.publisher.publish_commit(
        part2.stamp(5),
        vec![drafted(&m2, reply("two"))],
        0,
    ));
    let (entered_coalesced, release_coalesced) = part2.arm_group_begun();
    release_0.send(()).expect("release barrier");
    assert_eq!(
        task_0.await.expect("barrier task"),
        DurablePublicationOutcome::Shown
    );
    wait_gate(entered_coalesced).await;

    task_c1.abort();
    assert!(task_c1.await.expect_err("C1 cancelled").is_cancelled());
    release_coalesced.send(()).expect("release coalesced");

    let outcome_c2 = task_c2.await.expect("surviving C2 completes");
    assert_eq!(
        outcome_c2,
        DurablePublicationOutcome::Shown,
        "post-submit C1 cancel must keep C1's hub offer alive so C2 returns Shown (F1)"
    );
    assert_eq!(
        part2.group_begun_count.load(Ordering::SeqCst) - count_before_coalesced,
        1,
        "C1 and C2 must execute as one coalesced SQLite group commit"
    );
    assert_eq!(
        saved_payload_kinds(&part2.writer, &part2.key).await,
        ["turnStarted", "itemOpened", "itemOpened", "itemOpened"]
    );
    let InboxAppliedState::Live {
        last_applied_stamp,
        durable_coverage,
        ..
    } = part2.inbox.applied_state(part2.incarnation)
    else {
        panic!("expected live inbox");
    };
    assert_eq!(last_applied_stamp, Some(5));
    assert_eq!(durable_coverage, Some(4));
    assert_eq!(
        super::review_r2::assistant_texts(&part2).await,
        ["zero", "one", "two"]
    );
    assert!(part2.writer.is_idle(), "writer must return to idle");
}

#[tokio::test]
async fn same_batch_update_and_finish_delivers_live_suffix_before_closure() {
    let fixture = ClosureFixture::new(120).await;
    fixture.rebase_and_start("turn-1").await;
    let msg = named(ItemFamily::AgentMessage, "msg-s2a");
    fixture
        .commit_applied(3, vec![drafted(&msg, reply("Hel"))])
        .await;

    let mut cut = fixture
        .writer
        .capture_head_and_subscribe(&fixture.key)
        .await
        .expect("cut")
        .expect("history");
    assert_eq!(cut.open_parts.len(), 1);
    assert_eq!(cut.open_parts[0].text, "Hel");

    fixture
        .commit_applied(4, vec![drafted(&msg, reply("Hello")), completed(&msg)])
        .await;

    let mut changes = Vec::new();
    while let Ok(change) = cut.changes.try_recv() {
        changes.push(change);
    }
    assert_eq!(changes.len(), 3);
    match &changes[0] {
        SessionLiveChange::TextAdded(addition) => {
            assert_eq!(addition.from_byte, 3);
            assert_eq!(addition.text, "lo");
        }
        other => panic!("expected TextAdded first, got {other:?}"),
    }
    match &changes[1] {
        SessionLiveChange::Saved(event) => match &event.record.payload {
            SessionLogEventPayload::ItemFinished { item } => match &item.body {
                ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } => assert_eq!(text.text(), "Hello"),
                other => panic!("unexpected body: {other:?}"),
            },
            other => panic!("expected ItemFinished second, got {other:?}"),
        },
        other => panic!("expected Saved(ItemFinished) second, got {other:?}"),
    }
    assert!(matches!(changes[2], SessionLiveChange::PartClosed { .. }));
    fixture.assert_idle_no_open_parts().await;
}

#[tokio::test]
async fn same_batch_open_and_turn_end_delivers_live_text_before_closure() {
    let fixture = ClosureFixture::new(130).await;
    fixture.rebase_and_start("turn-1").await;

    let mut cut = fixture
        .writer
        .capture_head_and_subscribe(&fixture.key)
        .await
        .expect("cut")
        .expect("history");
    let msg = named(ItemFamily::AgentMessage, "msg-s2b");
    fixture
        .commit_applied(3, vec![drafted(&msg, reply("before")), finished("turn-1")])
        .await;

    let mut labels = Vec::new();
    let mut added_text = None;
    while let Ok(change) = cut.changes.try_recv() {
        match change {
            SessionLiveChange::Saved(ev) => match ev.record.payload {
                SessionLogEventPayload::ItemOpened { .. } => labels.push("saved:itemOpened"),
                SessionLogEventPayload::ItemFinished { .. } => labels.push("saved:itemFinished"),
                SessionLogEventPayload::TurnEnded { .. } => labels.push("saved:turnEnded"),
                other => panic!("unexpected saved payload: {other:?}"),
            },
            SessionLiveChange::PartRevision { part_revision, .. } => {
                assert_eq!(part_revision, 1);
                labels.push("partRevision");
            }
            SessionLiveChange::TextAdded(addition) => {
                assert_eq!(addition.from_byte, 0);
                added_text = Some(addition.text);
                labels.push("textAdded");
            }
            SessionLiveChange::PartClosed { .. } => labels.push("partClosed"),
            SessionLiveChange::HistoryReplaced { .. } => panic!("unexpected history replace"),
        }
    }
    assert_eq!(
        labels,
        [
            "saved:itemOpened",
            "partRevision",
            "textAdded",
            "saved:itemFinished",
            "partClosed",
            "saved:turnEnded",
        ]
    );
    assert_eq!(added_text.as_deref(), Some("before"));
    fixture.assert_idle_no_open_parts().await;
}

#[tokio::test]
async fn new_draft_after_running_projection_replacement_is_interrupted_on_turn_loss() {
    let fixture = ClosureFixture::new(140).await;
    fixture.rebase_and_start("turn-1").await;

    assert_eq!(
        fixture
            .publisher
            .publish_rebase(
                fixture.stamp(3),
                HubPublicationBaseline {
                    state: SessionState::Running,
                    turn_running: true,
                    active_turn_id: Some("turn-1".to_owned()),
                    history: HubHistoryAvailability::Unavailable,
                    ..baseline()
                },
            )
            .await,
        DurablePublicationOutcome::Shown
    );

    let m2 = named(ItemFamily::AgentMessage, "msg-s3-after-rebase");
    fixture
        .commit_applied(4, vec![drafted(&m2, reply("after-rebase"))])
        .await;
    fixture.commit_applied(5, vec![ended("turn-1")]).await;

    let events = fixture.read_events().await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemOpened", "itemInterrupted", "turnEnded"]
    );
    let SessionLogEventPayload::ItemOpened { item: opened } = &events[1].record.payload else {
        panic!("expected ItemOpened at index 1");
    };
    let SessionLogEventPayload::ItemInterrupted { item: interrupted } = &events[2].record.payload
    else {
        panic!("expected ItemInterrupted at index 2");
    };
    assert_eq!(opened.id, interrupted.id);
    assert_eq!(opened.order, interrupted.order);
    assert_eq!(
        opened.turn.as_ref().map(|t| t.as_str()),
        Some("turn-1"),
        "new draft after running-turn rebase must retain turn-1"
    );
    assert!(matches!(
        &events[3].record.payload,
        SessionLogEventPayload::TurnEnded {
            outcome: TurnEndOutcome::Lost,
            ..
        }
    ));
    fixture.assert_idle_no_open_parts().await;
}

#[tokio::test]
async fn coalesced_refusal_replay_preserves_original_publication_age_while_blocked() {
    // Run the writer on an isolated OS thread while this `current_thread` runtime owns the
    // detached queue driver: after releasing `release_ab` without yielding, the writer completes
    // `record_health` and sends the refusal before the detached driver can be polled even once.
    let fixture = ClosureFixture::with_isolated_writer(150).await;
    fixture.rebase_and_start("turn-1").await;

    let (entered_0, release_0) = fixture.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-r48-barrier");
    let m1 = named(ItemFamily::AgentMessage, "msg-r48-valid-b");
    let task_0 = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&m0, reply("barrier"))],
        0,
    ));
    wait_gate(entered_0).await;

    // Enqueue `[A (invalid), B (valid)]` at `T0 = 0ms`.
    let task_a = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(4),
        vec![finished("wrong-turn")],
        0,
    ));
    let task_b = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(5),
        vec![drafted(&m1, reply("valid-b"))],
        0,
    ));

    let (entered_ab, release_ab) = fixture.arm_group_begun();
    release_0.send(()).expect("release barrier");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Shown
    );
    wait_gate(entered_ab).await;

    // Hold `SessionHistory` and advance past `behind_after = 1s` (`Stalled`).
    let held_history = fixture
        .hub
        .hold_history_for_test(fixture.session.clone())
        .await;
    fixture
        .clock
        .advance(Duration::from_millis(1200))
        .expect("advance clock");
    assert_eq!(
        fixture.writer.admit_new_turn(&fixture.key),
        NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Stalled),
    );
    // Release writer WITHOUT yielding `current_thread` so the detached driver cannot wake yet.
    release_ab.send(()).expect("release coalesced [A, B]");
    let handoff = loop {
        let cur = fixture.writer.admit_new_turn(&fixture.key);
        if cur != NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Stalled) {
            break cur;
        }
        std::thread::yield_now();
    };
    assert_eq!(
        handoff,
        NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Overdue),
        "admission must stay Overdue across writer record_health -> driver wakeup handoff"
    );
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        fixture.writer.admit_new_turn(&fixture.key),
        NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Overdue),
        "replay blocked on SessionHistory must preserve original T0 publication age"
    );
    drop(held_history);
    assert!(matches!(
        task_a.await.expect("task A"),
        DurablePublicationOutcome::NotShown
    ));
    assert_eq!(
        task_b.await.expect("task B"),
        DurablePublicationOutcome::NotShown
    );
    assert_eq!(fixture.publisher.saves().status().lost, 1);
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemOpened", "itemOpened"]
    );
    assert!(fixture.writer.is_idle());
    assert_eq!(
        fixture.writer.admit_new_turn(&fixture.key),
        NewTurnAdmission::Admitted
    );
}

#[test]
fn review_674_dropped_reader_offer_after_confirmation_finishes_without_loss() {
    use futures_util::FutureExt;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (fixture, held, reply) = runtime.block_on(async {
        let fixture = ClosureFixture::new(390).await;
        fixture.rebase_and_start("turn-1").await;
        // Block only the detached reader offer, after the writer has confirmed the save.
        let held = super::OrderedTurn::take(&fixture.publisher.previous_offer);
        let reply = fixture
            .publisher
            .publish_commit(fixture.stamp(3), vec![finished("turn-1")], 0);
        let saves = fixture.publisher.saves();
        super::within_steps("confirmed before offering", async {
            while saves.status().unsaved != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(fixture.read_events().await.len(), 2);
        assert!(saves.settled().now_or_never().is_none());
        (fixture, held, reply)
    });
    drop(runtime);
    let saves = fixture.publisher.saves();
    assert_eq!(
        reply.now_or_never(),
        Some(DurablePublicationOutcome::NotShown)
    );
    assert_eq!(saves.status(), Default::default());
    assert_eq!(
        saves.settled().now_or_never(),
        Some(()),
        "a dropped reader left the book open"
    );
    drop(held);
}
