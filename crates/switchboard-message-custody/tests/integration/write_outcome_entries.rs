//! R13 through the running custody task: every write a sender session settled before a minute
//! mark reaches that session as one short entry at the mark, an entry the session was not
//! ready for waits for the next mark merged with what settled since, and a written entry is
//! never offered again.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Integration fixtures fail at the unexpected store, clock or custody result."
)]

use router_clock::ClockNow as _;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    InboxStore, MachineLocalStore, NewOutboxItem, OutboxQueuedWrite,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_submission::{Submission, SubmissionPayload},
    custody_task::{CustodyRunGroup, CustodyTaskEvent, CustodyTaskHandle, custody_task},
    flush_marks::next_mark_after,
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
    outbox_dispatch::FlushReport,
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
};
use tokio::sync::{Notify, mpsc, watch};
use workspace_ids::{MachineId, SessionRef};

use super::{
    batch_replay::{KnownRecipient, NoFlushJitter, ScriptedBatchLane, new_admission},
    custody_task::ObserveTask,
    outbox_timing::{direct_message, manual_clock, open_outbox, thread_post},
};

const MARK_MS: i64 = 1_763_380_800_000;
const MINUTE: Duration = Duration::from_secs(60);
const MACHINE: &str = "019f0000-0000-7000-8000-000000000011";

/// Blocks one readiness check until released, to show handover still working while other tasks
/// have already moved on to the next mark.
struct ReadyGate {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

/// The sender's managed session: it takes an entry only while open, writes it, and records
/// every entry it is offered and every time it is asked.
struct SenderSession {
    open: AtomicBool,
    asked: watch::Sender<usize>,
    offered: Arc<watch::Sender<Vec<String>>>,
    clock: Arc<ManualClock>,
    next_ready_gate: Mutex<Option<ReadyGate>>,
}

impl SenderSession {
    fn hold_next_ready(&self) -> ReadyGate {
        let gate = ReadyGate {
            entered: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        };
        *self.next_ready_gate.lock().unwrap() = Some(ReadyGate {
            entered: gate.entered.clone(),
            release: gate.release.clone(),
        });
        gate
    }
}

struct SenderRun {
    offered: Arc<watch::Sender<Vec<String>>>,
    clock: Arc<ManualClock>,
}

impl ManagedNoticeRun for SenderRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        assert!(
            notice.write_outcomes().is_some(),
            "only outcome entries are owed"
        );
        let taken = notice.while_live(|| {
            self.offered
                .send_modify(|offered| offered.push(notice.text()));
        });
        assert!(taken.is_some());
        let taken_at = self.clock.utc_now();
        Box::pin(std::future::ready(NoticeWriteOutcome::Written { taken_at }))
    }
}

impl ManagedNoticePort for SenderSession {
    fn ready<'a>(
        &'a self,
        _target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let gate = self.next_ready_gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            self.asked.send_modify(|asked| *asked += 1);
            if self.open.load(Ordering::SeqCst) {
                Ok(Box::new(SenderRun {
                    offered: self.offered.clone(),
                    clock: self.clock.clone(),
                }) as Box<dyn ManagedNoticeRun>)
            } else {
                Err(NoticeDeferred::WaitingForSession)
            }
        })
    }
}

struct Running {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    lane: Arc<ScriptedBatchLane>,
    sender: Arc<SenderSession>,
    calls: CustodyTaskHandle,
    group: CustodyRunGroup,
    events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
    handover_marks: watch::Receiver<Option<SyncTime>>,
}

impl Running {
    /// Custody twenty seconds before the first mark, its sender session open or not.
    async fn start(open: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("machine_local.sqlite");
        let clock = manual_clock(MARK_MS - 20_000);
        let machine: MachineId = MACHINE.parse().unwrap();
        let lane = Arc::new(ScriptedBatchLane::new(
            new_admission(machine.clone(), clock.clone()),
            clock.clone(),
            Default::default(),
        ));
        let outbox = OutboxWork::new(Box::new(open_outbox(&path).await), clock.clone())
            .with_session_proof(crate::fixture_session_proof::fixture_session_proof());
        let inbox = RecipientInbox::new(
            InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
            machine,
            Arc::new(KnownRecipient),
            clock.clone(),
        );
        let sender = Arc::new(SenderSession {
            open: AtomicBool::new(open),
            asked: watch::channel(0).0,
            offered: Arc::new(watch::channel(Vec::new()).0),
            clock: clock.clone(),
            next_ready_gate: Mutex::new(None),
        });
        let mut custody = CustodyLink::new(
            lane.clone(),
            clock.clone(),
            Arc::new(NoFlushJitter),
            outbox,
            inbox,
        )
        .with_notice_port(sender.clone());
        let handover_marks = custody.observe_handover_marks();
        let (observed, events) = mpsc::unbounded_channel();
        let (calls, group) = custody_task(custody, Arc::new(ObserveTask(observed)));
        Self {
            _root: root,
            clock,
            lane,
            sender,
            calls,
            group,
            events,
            handover_marks,
        }
    }

    async fn submit(&self, item: NewOutboxItem) {
        let payload = match item.payload {
            OutboxQueuedWrite::Workspace(request) => SubmissionPayload::Workspace(request),
            OutboxQueuedWrite::SendMessage {
                request_id,
                message,
            } => SubmissionPayload::SendMessage {
                request: request_id,
                message,
            },
        };
        assert!(matches!(
            self.calls.submit(item.caller, payload).await,
            Submission::InOutbox(_)
        ));
    }

    /// The deadline of the next mark, where the handover runner waits between marks.
    fn next_mark_wake(&self) -> ClockInstant {
        self.clock.wall_deadline(next_mark_after(self.clock.now()))
    }

    /// Moves to the next mark once custody and handover wait for it.
    async fn to_next_mark(&self) {
        self.mark_finished().await;
        let wake = self.next_mark_wake();
        self.clock.not_due_check_now(wake).await;
        self.clock
            .advance(wake.saturating_duration_since(self.clock.monotonic_now()))
            .unwrap();
    }

    /// The next flush report, skipping other diagnostics.
    async fn next_flush(&mut self) -> FlushReport {
        loop {
            match self.events.recv().await.unwrap() {
                CustodyTaskEvent::Flush(report) => return report,
                CustodyTaskEvent::Failed(error) => panic!("custody failed: {error}"),
                CustodyTaskEvent::Receipt(_) | CustodyTaskEvent::Operator(_) => {}
            }
        }
    }

    /// Waits until the handover runner itself has finished this mark (or startup recovery)
    /// and moved on to the next one, independent of other tasks sharing the clock.
    async fn mark_finished(&self) {
        let target = next_mark_after(self.clock.now());
        self.handover_marks
            .clone()
            .wait_for(|mark| *mark >= Some(target))
            .await
            .unwrap();
    }

    fn asked(&self) -> usize {
        *self.sender.asked.borrow()
    }

    /// Every entry offered so far, read once the mark's handover has finished, so a missing
    /// entry fails the assertion instead of waiting.
    async fn offered_after_mark(&self) -> Vec<String> {
        self.mark_finished().await;
        self.sender.offered.borrow().clone()
    }

    async fn stop(self) {
        self.group.request_stop();
        self.group.join().await.unwrap();
    }
}

#[tokio::test]
async fn ten_sends_in_one_minute_reach_the_sender_as_one_entry_at_the_next_mark() {
    // Arrange: ten posts for the first mark; their answers are held until the mark's
    // handover has run, so they settle inside the minute after it.
    let mut running = Running::start(true).await;
    let gate = running.lane.hold_next_batch();
    for seed in 1..=10 {
        running.submit(thread_post(seed)).await;
    }

    // Act
    running.to_next_mark().await;
    gate.entered.notified().await;
    running.mark_finished().await;
    gate.release.notify_one();
    let flush = running.next_flush().await;
    let before_mark = running.sender.offered.borrow().clone();
    running.to_next_mark().await;
    let entries = running.offered_after_mark().await;
    running.to_next_mark().await;
    let after = running.offered_after_mark().await;

    // Assert
    assert_eq!(flush.answered.len(), 10);
    assert!(before_mark.is_empty(), "outcomes wait for the minute mark");
    assert_eq!(entries, vec!["Outbox outcomes: 10 accepted.".to_owned()]);
    assert_eq!(after, entries, "one entry, never repeated");
    assert_eq!(running.asked(), 1);
    running.stop().await;
}

#[tokio::test]
async fn a_closed_session_gets_one_merged_entry_with_each_refusal_once_it_opens() {
    // Arrange: eight posts and two messages Central refuses, for the first mark.
    let mut running = Running::start(false).await;
    running.lane.refuse_messages_to(MACHINE.parse().unwrap());
    let gate = running.lane.hold_next_batch();
    for seed in 1..=8 {
        running.submit(thread_post(seed)).await;
    }
    let refused = [direct_message(9), direct_message(10)];
    for item in refused.clone() {
        running.submit(item).await;
    }
    running.to_next_mark().await;
    gate.entered.notified().await;
    running.mark_finished().await;
    gate.release.notify_one();
    let first = running.next_flush().await;

    // Act: closed at the next mark; a later post settles; closed again; then open.
    running.to_next_mark().await;
    running.mark_finished().await;
    let asked_while_closed = running.asked();
    running.submit(thread_post(11)).await;
    let later_gate = running.lane.hold_next_batch();
    running.to_next_mark().await;
    later_gate.entered.notified().await;
    running.mark_finished().await;
    let asked_again = running.asked();
    later_gate.release.notify_one();
    let later = running.next_flush().await;
    running.sender.open.store(true, Ordering::SeqCst);
    running.to_next_mark().await;
    let entries = running.offered_after_mark().await;
    running.to_next_mark().await;
    let after = running.offered_after_mark().await;

    // Assert
    assert_eq!((first.answered.len(), later.answered.len()), (10, 1));
    assert_eq!(
        (asked_while_closed, asked_again),
        (1, 2),
        "asked once a mark while closed"
    );
    assert_eq!(
        entries,
        vec![format!(
            "Outbox outcomes: 9 accepted; refused {}: the recipient session is unknown; \
             refused {}: the recipient session is unknown.",
            refused[0].request, refused[1].request
        )]
    );
    assert_eq!(after, entries, "one entry, never repeated");
    assert_eq!(running.asked(), 3, "asked once a mark until written");
    running.stop().await;
}

#[tokio::test]
async fn a_write_that_never_left_reaches_the_sender_as_ended_at_the_mark_after_its_deadline() {
    // Arrange: Central is unreachable, so the post never leaves the Mac.
    let mut running = Running::start(true).await;
    running.lane.set_connected(None);
    let post = thread_post(1);
    let request = post.request.clone();
    running.submit(post).await;

    // Act: fifteen minutes on, the write ends; the next mark tells the sender.
    running.mark_finished().await;
    running.clock.advance(15 * MINUTE).unwrap();
    let ended = loop {
        let report = running.next_flush().await;
        if !report.ended.is_empty() {
            break report;
        }
    };
    let before_mark = running.sender.offered.borrow().clone();
    running.to_next_mark().await;
    let entries = running.offered_after_mark().await;

    // Assert
    assert_eq!(ended.ended.len(), 1);
    assert!(
        before_mark.is_empty(),
        "the ending waits for the minute mark"
    );
    assert_eq!(
        entries,
        vec![format!(
            "Outbox outcomes: 0 accepted; ended {request}: not sent."
        )]
    );
    assert_eq!(
        running.clock.now().unix_millis() % 60_000,
        0,
        "told on a minute mark"
    );
    running.stop().await;
}

#[tokio::test]
async fn mark_finished_waits_for_handover_even_when_another_timer_waits_for_the_next_mark() {
    // Arrange: ten posts settle inside the minute after the first mark; hold handover's
    // readiness check at the second mark, where timers already wait for the third one.
    let mut running = Running::start(true).await;
    let gate = running.lane.hold_next_batch();
    for seed in 1..=10 {
        running.submit(thread_post(seed)).await;
    }
    running.to_next_mark().await;
    gate.entered.notified().await;
    running.mark_finished().await;
    gate.release.notify_one();
    let flush = running.next_flush().await;
    assert_eq!(flush.answered.len(), 10);

    // Act: move to the second mark with handover held inside its readiness check.
    let ready_gate = running.sender.hold_next_ready();
    running.to_next_mark().await;
    tokio::select! {
        biased;
        () = ready_gate.entered.notified() => {}
        () = running.mark_finished() => {
            panic!("handover finished the mark without asking the session")
        }
    }
    // A timer has checked the third mark while handover is still in the second one: the
    // sending task's, or handover's own limit for this visit. The old clock-only wait took
    // any of them, so it returns now with nothing offered yet.
    running
        .clock
        .not_due_check_now(running.next_mark_wake())
        .await;
    assert!(
        running.sender.offered.borrow().is_empty(),
        "old clock-only wait resolves before handover offers the entry"
    );
    {
        let mut waiting = std::pin::pin!(running.mark_finished());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(
            waiting.as_mut().poll(&mut cx).is_pending(),
            "handover mark signal must stay pending while handover is still in the mark"
        );
        ready_gate.release.notify_one();
        waiting.await;
    }

    // Assert
    assert_eq!(
        running.sender.offered.borrow().clone(),
        vec!["Outbox outcomes: 10 accepted.".to_owned()]
    );
    running.stop().await;
}
