//! Single-flight coalesced staging queue proofs (DEL-12, B1/B2/R48):
//! 1. Back-to-back saving batches queued behind an active save coalesce into one SQLite group
//!    commit, persist in exact owner order, and leave `writer.is_idle() == true`.
//! 2. When a coalesced run `[A, B]` hits `LogRefused`, SQLite rolls back atomically, `log_record`
//!    reverts in reverse order, A leaks zero live bytes (`B2`) and fails with `LogRefused`, and
//!    B replays individually against the reverted `log_record` to close the open reply before
//!    `TurnEnded` (`B1`).

use std::{
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use message_board::SessionRef;
use router_clock::RuntimeClock;
use session_event_model::ItemFamily;
use switchboard_session_log::{PlaceWindow, SessionLogFaultPoint, SessionLogKey, SessionLogStore};
use switchboard_session_payloads::{AssistantBody, ItemBody};

use tokio_util::sync::CancellationToken;

use super::{
    baseline, fixed_v7,
    recovery::{completed, drafted, finished, named, reply, saved_payload_kinds},
    started,
};
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, RecordingBudget,
    SessionLiveChange, SessionLogWriter, owner_inbox::HubPublicationStamp, session_log_key,
};

type FaultGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

struct ProbedFixture {
    _root: tempfile::TempDir,
    writer: Arc<SessionLogWriter>,
    publisher: DurablePublisher,
    key: SessionLogKey,
    incarnation: uuid::Uuid,
    group_begun_count: Arc<AtomicUsize>,
    gate: Arc<Mutex<Option<FaultGate>>>,
    stop: CancellationToken,
}

impl ProbedFixture {
    async fn new(seed: u64) -> Self {
        let root = tempfile::tempdir().expect("tempdir");

        let clock: Arc<dyn RuntimeClock> =
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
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
                if let Some((entered, release)) = probe_gate.lock().expect("gate").take() {
                    let _ = entered.send(());
                    let _ = release.recv();
                }
            }
        }));
        let (writer, writer_task) =
            SessionLogWriter::with_store(log_store, Arc::clone(&clock), RecordingBudget::default());
        writer.run_startup_recovery().await.expect("repair");
        let stop = CancellationToken::new();
        tokio::spawn(writer_task.run(stop.clone()));
        let hub = Arc::new(
            ProviderSessionEventHub::new(
                clock,
                Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
            )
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
        tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
        let key = session_log_key(&session);
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox);
        Self {
            _root: root,
            writer,
            publisher,
            key,
            incarnation,
            group_begun_count,
            gate,
            stop,
        }
    }

    fn stamp(&self, sequence: u64) -> HubPublicationStamp {
        HubPublicationStamp {
            incarnation: self.incarnation,
            sequence,
        }
    }

    fn arm_group_begun(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().expect("gate") = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }
}

async fn wait_gate_entered(entered: std::sync::mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || entered.recv())
        .await
        .expect("join")
        .expect("fault gate entered");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coalesced_burst_commits_in_one_group_and_leaves_writer_idle() {
    let fx = ProbedFixture::new(50).await;
    assert_eq!(
        fx.publisher.publish_rebase(fx.stamp(1), baseline()).await,
        DurablePublicationOutcome::Applied
    );

    let (entered_rx, release_tx) = fx.arm_group_begun();
    let batch0 = tokio::spawn(
        fx.publisher
            .publish_commit(fx.stamp(2), vec![started("turn-1")], 0),
    );
    wait_gate_entered(entered_rx).await;
    let groups_after_batch0_started = fx.group_begun_count.load(Ordering::SeqCst);
    assert_eq!(groups_after_batch0_started, 1);

    // Queue 4 valid saving batches while Batch 0 is held in flight: all 4 MUST coalesce into
    // one single SQLite group commit once Batch 0 completes.
    let msg1 = named(ItemFamily::AgentMessage, "burst-1");
    let msg2 = named(ItemFamily::AgentMessage, "burst-2");
    let batch1 = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(3),
        vec![drafted(&msg1, reply("first"))],
        0,
    ));
    let batch2 = tokio::spawn(
        fx.publisher
            .publish_commit(fx.stamp(4), vec![completed(&msg1)], 0),
    );
    let batch3 = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(5),
        vec![drafted(&msg2, reply("second")), completed(&msg2)],
        0,
    ));
    let batch4 = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(6),
        vec![finished("turn-1")],
        0,
    ));
    for _ in 0..30 {
        tokio::task::yield_now().await;
    }

    release_tx.send(()).expect("release Batch 0");
    assert_eq!(
        batch0.await.expect("b0"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        batch1.await.expect("b1"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        batch2.await.expect("b2"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        batch3.await.expect("b3"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        batch4.await.expect("b4"),
        DurablePublicationOutcome::Applied
    );

    assert_eq!(
        fx.group_begun_count.load(Ordering::SeqCst),
        groups_after_batch0_started + 1,
        "all 4 waiting saving batches coalesced into one SQLite group commit"
    );
    assert_eq!(
        saved_payload_kinds(&fx.writer, &fx.key).await,
        [
            "turnStarted",
            "itemOpened",
            "itemFinished",
            "itemFinished",
            "turnEnded"
        ]
    );
    assert!(
        fx.writer.is_idle(),
        "coalesced reservations must all be accounted answered before returning"
    );
    fx.stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coalesced_b1_refusal_rolls_back_atomically_and_replays_individually() {
    let fx = ProbedFixture::new(60).await;
    assert_eq!(
        fx.publisher.publish_rebase(fx.stamp(1), baseline()).await,
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        fx.publisher
            .publish_commit(fx.stamp(2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Applied
    );
    let mut live = fx
        .writer
        .capture_head_and_subscribe(&fx.key)
        .await
        .expect("subscribe")
        .expect("log exists");

    // Hold Batch 0 (`ItemOpened("partial")`) at `GroupBegun`, then queue BOTH Batch A (invalid
    // turn end + open-part update `"partial-leaked"` + Completed) and Batch B (`TurnEnded`)
    // behind it so `[A, B]` coalesce into one driver turn after Batch 0 finishes.
    let reply_msg = named(ItemFamily::AgentMessage, "coalesced-b1-reply");
    let (entered_rx, release_tx) = fx.arm_group_begun();
    let batch0 = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(3),
        vec![drafted(&reply_msg, reply("partial"))],
        0,
    ));
    wait_gate_entered(entered_rx).await;

    let batch_a = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(4),
        vec![
            drafted(&reply_msg, reply("partial-leaked")),
            completed(&reply_msg),
            finished("wrong-turn"),
        ],
        0,
    ));
    let batch_b = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(5),
        vec![finished("turn-1")],
        0,
    ));
    for _ in 0..30 {
        tokio::task::yield_now().await;
    }

    release_tx.send(()).expect("release Batch 0");
    let outcome0 = batch0.await.expect("join b0");
    let outcome_a = batch_a.await.expect("join A");
    let outcome_b = batch_b.await.expect("join B");

    assert_eq!(outcome0, DurablePublicationOutcome::Applied);
    assert!(
        matches!(outcome_a, DurablePublicationOutcome::LogRefused(_)),
        "Batch A must be refused individually after coalesced rollback: {outcome_a:?}"
    );
    // Batch B's inbox stamp (5) is out of sequence after stamp 4 was refused, while its SQLite
    // replay succeeded and closed the still-open reply before TurnEnded.
    assert_eq!(outcome_b, DurablePublicationOutcome::Refused);
    assert_eq!(
        saved_payload_kinds(&fx.writer, &fx.key).await,
        ["turnStarted", "itemOpened", "itemFinished", "turnEnded"],
        "Batch B re-planned against the reverted log_record and closed the open reply before TurnEnded"
    );

    // Verify zero bytes from refused Batch A ("-leaked") reached live subscribers or SQLite.
    let mut live_texts = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        if let SessionLiveChange::TextAdded(addition) = change {
            live_texts.push(addition.text);
        }
    }
    assert_eq!(
        live_texts,
        ["partial"],
        "refused Batch A must leak zero live bytes into SessionLogLive"
    );
    let head = fx
        .writer
        .head(&fx.key)
        .await
        .expect("head")
        .expect("log exists");
    let saved_items = fx
        .writer
        .items_as_of(
            &head.history_id,
            switchboard_session_log::ItemCut {
                event_number: head.newest_event_number,
                last_item_place: head.last_item_place,
            },
            PlaceWindow::Older {
                before: None,
                limit: 10,
            },
        )
        .await
        .expect("saved items");
    let [saved_reply] = saved_items.as_slice() else {
        panic!("expected exactly one saved reply: {saved_items:?}");
    };
    let ItemBody::Assistant {
        body: AssistantBody::Message { text },
        ..
    } = &saved_reply.item.body
    else {
        panic!("expected assistant message: {:?}", saved_reply.item);
    };
    assert_eq!(
        text.text(),
        "partial",
        "Batch B must finish the reply with its committed text, never refused Batch A's text"
    );
    let cut = fx
        .writer
        .capture_head_and_subscribe(&fx.key)
        .await
        .expect("cut")
        .expect("log exists");
    assert!(
        cut.open_parts.is_empty(),
        "live parts must be closed after Batch B ends the turn: {:?}",
        cut.open_parts
    );
    assert!(fx.writer.is_idle(), "writer must be idle after replay");
    fx.stop.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coalesced_open_and_finish_delivers_live_text_in_causal_order() {
    let fx = ProbedFixture::new(70).await;
    assert_eq!(
        fx.publisher.publish_rebase(fx.stamp(1), baseline()).await,
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        fx.publisher
            .publish_commit(fx.stamp(2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Applied
    );
    let mut live = fx
        .writer
        .capture_head_and_subscribe(&fx.key)
        .await
        .expect("subscribe")
        .expect("log exists");

    // Hold a barrier batch (`msg-barrier`) at `GroupBegun`, then queue BOTH a drafted reply
    // (`ItemOpened` + live `"before"`) AND `Completed` (`ItemFinished` + `"before"`) so they
    // coalesce into ONE SQLite commit.
    let barrier = named(ItemFamily::AgentMessage, "barrier");
    let reply_msg = named(ItemFamily::AgentMessage, "coalesced-live-reply");
    let (entered_rx, release_tx) = fx.arm_group_begun();
    let batch0 = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(3),
        vec![drafted(&barrier, reply("ok")), completed(&barrier)],
        0,
    ));
    wait_gate_entered(entered_rx).await;
    let groups_after_barrier = fx.group_begun_count.load(Ordering::SeqCst);

    let open_batch = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(4),
        vec![drafted(&reply_msg, reply("before"))],
        0,
    ));
    let finish_batch = tokio::spawn(fx.publisher.publish_commit(
        fx.stamp(5),
        vec![completed(&reply_msg)],
        0,
    ));
    for _ in 0..30 {
        tokio::task::yield_now().await;
    }

    release_tx.send(()).expect("release barrier");
    assert_eq!(
        batch0.await.expect("join barrier"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        open_batch.await.expect("join open"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        finish_batch.await.expect("join finish"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        fx.group_begun_count.load(Ordering::SeqCst),
        groups_after_barrier + 1,
        "open and finish coalesced into one SQLite group commit"
    );

    let mut events = Vec::new();
    while let Ok(change) = live.changes.try_recv() {
        let label = match change {
            SessionLiveChange::Saved(event) => format!("saved {}", event.record.payload.kind()),
            SessionLiveChange::PartRevision { part_revision, .. } => {
                format!("revision {part_revision}")
            }
            SessionLiveChange::TextAdded(addition) => {
                format!("text {} {}", addition.from_byte, addition.text)
            }
            SessionLiveChange::PartClosed { .. } => "closed".to_owned(),
            SessionLiveChange::HistoryReplaced { .. } => "replaced".to_owned(),
        };
        events.push(label);
    }
    assert_eq!(
        events,
        [
            "saved itemFinished",
            "saved itemOpened",
            "revision 1",
            "text 0 before",
            "saved itemFinished",
            "closed",
        ],
        "coalesced open+finish must deliver live text strictly between ItemOpened and ItemFinished"
    );
    let cut = fx
        .writer
        .capture_head_and_subscribe(&fx.key)
        .await
        .expect("cut")
        .expect("log exists");
    assert!(
        cut.open_parts.is_empty(),
        "no leftover open parts after coalesced finish: {:?}",
        cut.open_parts
    );
    assert!(
        fx.writer.is_idle(),
        "writer must be idle after coalesced save"
    );
    fx.stop.cancel();
}
