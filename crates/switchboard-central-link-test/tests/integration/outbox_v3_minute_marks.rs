//! V3 / R6 against a real Tokio Central: over an hour of sends on the injected clock, every
//! frame that carries outbox writes starts within three seconds of a minute mark, no write
//! leaves before the mark its receipt named, and one frame a mark carries every write waiting.
//!
//! The Mac's real link driver, custody and SQLite store run against in-process Central. A thin
//! lane in front of the driver's records each write frame custody hands it: when, which writes,
//! and whether it reached the socket. The clock moves to custody's own wake for each mark, then
//! in quarter seconds while the link needs time (its renewals and redials run on this clock).
#![expect(
    clippy::panic,
    reason = "The journey reports the exact unexpected custody or wire outcome."
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use central_link_client::{
    AdmittedConnection, CorrelatedReceiptResults, CorrelatedRequestReply, CorrelatedStatusReply,
    ImmediateRequestCommand, LinkLaneDisposition, LinkLaneEvent, ReadyLinkLane,
    RegisteredConnection, RequestStatusCommand, SubmitReceiptsCommand, WriteBatchCommand,
    WriteBatchDisposition,
};
use central_link_protocol::ReplyPayload;
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_central_link::link_lane::LinkLaneHandle;
use switchboard_machine_core_store::{InboxStore, MachineLocalOutbox, MachineLocalStore};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_submission::{Submission, SubmissionPayload},
    custody_task::{CustodyTaskEvent, custody_task},
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
    outbox_dispatch::FlushReport,
    outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
};
use switchboard_message_system::test_support::RecordCustody;
use tokio::sync::{mpsc, watch};
use workspace_ids::{MachineId, RequestId, SessionRef};
use workspace_model::{
    Caller, PostText,
    central_mail::{CentralMailResult, MessageDelivery, SendMessageRequest},
};

use super::{
    custody_journey::{CustodyJourney, KnownDeliverySession},
    quiet_link_clock::advance_quietly,
};

const MARKS: u16 = 60;
const DRAIN_MARKS: u16 = 3;
const MINUTE_MS: i64 = 60_000;
const WINDOW_MS: i64 = 3_000;
const STEP: Duration = Duration::from_millis(250);

/// One write frame custody handed the driver.
#[derive(Clone, Debug)]
struct WriteFrame {
    started: SyncTime,
    writes: Vec<RequestId>,
    /// Whether it reached the socket, rather than being refused before any byte left.
    left: bool,
}

impl WriteFrame {
    /// The minute mark nearest the frame's start.
    fn mark(&self) -> i64 {
        (self.started.unix_millis() + MINUTE_MS / 2).div_euclid(MINUTE_MS) * MINUTE_MS
    }
}

/// The driver's lane, recording each write frame custody hands it.
struct FrameRecorder {
    lane: LinkLaneHandle,
    clock: Arc<ManualClock>,
    frames: Mutex<Vec<WriteFrame>>,
}

type Pending<'lane, T> = Pin<Box<dyn Future<Output = T> + Send + 'lane>>;

impl ReadyLinkLane for FrameRecorder {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.lane.watch_admitted()
    }

    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.lane.watch_registered()
    }

    fn submit_write_batch(&self, command: WriteBatchCommand) -> Pending<'_, WriteBatchDisposition> {
        let started = self.clock.now();
        let writes = command
            .requests
            .requests()
            .iter()
            .filter_map(|request| request.payload().write_request_id().cloned())
            .collect();
        let sent = self.lane.submit_write_batch(command);
        Box::pin(async move {
            let disposition = sent.await;
            self.frames
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(WriteFrame {
                    started,
                    writes,
                    left: !matches!(disposition, WriteBatchDisposition::NotReached { .. }),
                });
            disposition
        })
    }

    fn submit_receipts(
        &self,
        command: SubmitReceiptsCommand,
    ) -> Pending<'_, LinkLaneDisposition<CorrelatedReceiptResults>> {
        self.lane.submit_receipts(command)
    }

    fn request_status(
        &self,
        command: RequestStatusCommand,
    ) -> Pending<'_, LinkLaneDisposition<CorrelatedStatusReply>> {
        self.lane.request_status(command)
    }

    fn submit_immediate_request(
        &self,
        command: ImmediateRequestCommand,
    ) -> Pending<'_, LinkLaneDisposition<CorrelatedRequestReply>> {
        self.lane.submit_immediate_request(command)
    }

    fn next_event(&self) -> Pending<'_, Option<LinkLaneEvent>> {
        self.lane.next_event()
    }
}

/// The seconds into minute `minute` at which the hour's schedule sends: one or two sends a
/// minute, spread over every second from 4 to 53, never within seven seconds of a mark.
fn send_offsets(minute: u16) -> Vec<u16> {
    let mut offsets = vec![4 + (minute * 17) % 50];
    if minute.is_multiple_of(3) {
        offsets.push(4 + (minute * 29 + 11) % 50);
    }
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fn request(minute: u16, index: usize) -> RequestId {
    format!("019f0000-0000-7000-8000-0000{minute:04x}{index:04x}")
        .parse()
        .unwrap()
}

async fn next_flush(events: &mut mpsc::UnboundedReceiver<CustodyTaskEvent>) -> FlushReport {
    loop {
        match events.recv().await {
            Some(CustodyTaskEvent::Flush(report)) => return report,
            Some(CustodyTaskEvent::Failed(error)) => panic!("custody failed: {error}"),
            Some(CustodyTaskEvent::Receipt(_) | CustodyTaskEvent::Operator(_)) => {}
            None => panic!("custody stopped before its flush"),
        }
    }
}

#[tokio::test]
async fn v3_r6_an_hour_of_sends_leaves_the_mac_only_on_minute_marks() {
    // Arrange
    let clock = Arc::new(ManualClock::new("2030-03-17T17:46:40Z".parse().unwrap()));
    let journey = CustodyJourney::start(clock.clone()).await;
    let machine: MachineId = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
    let session = SessionRef {
        machine_id: machine.clone(),
        session_id: "v3-r6-session".parse().unwrap(),
    };
    let caller = Caller::Session(session.clone());
    let jitter = Arc::new(MachineFlushJitter::new(&machine));
    let database = journey.central.root_path().join("v3-r6.sqlite");
    let recorder = Arc::new(FrameRecorder {
        lane: journey.lane.clone(),
        clock: clock.clone(),
        frames: Mutex::new(Vec::new()),
    });
    let custody = CustodyLink::new(
        recorder.clone(),
        clock.clone(),
        jitter.clone(),
        OutboxWork::new(
            Box::new(MachineLocalOutbox::new(
                MachineLocalStore::open(&database).await.unwrap(),
            )),
            clock.clone(),
        )
        .with_session_proof(
            crate::registered_session_fixture::fixture_custody_proof(&journey.central, &session)
                .await,
        ),
        RecipientInbox::new(
            InboxStore::new(MachineLocalStore::open(&database).await.unwrap()),
            machine,
            Arc::new(KnownDeliverySession {
                session_id: session.session_id.clone(),
            }),
            clock.clone(),
        ),
    );
    let (sink, mut events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(RecordCustody(sink)));
    let first_mark = next_mark_after(next_mark_after(clock.now()));
    let admitted = journey.lane.watch_admitted();
    let mut waits = journey.driver_waits.clone();
    let mut anchor = admitted.borrow().clone().unwrap().clock_anchor;
    let mut named_marks: BTreeMap<RequestId, SyncTime> = BTreeMap::new();
    let mut answered: BTreeSet<RequestId> = BTreeSet::new();

    // Act: an hour of minutes, each with its sends, then its mark; a few quiet marks after the
    // hour let a write whose answer was lost settle.
    for minute in 0..MARKS + DRAIN_MARKS {
        let mark =
            SyncTime::from_unix_millis(first_mark.unix_millis() + i64::from(minute) * MINUTE_MS);
        let offsets = if minute < MARKS {
            send_offsets(minute)
        } else {
            Vec::new()
        };
        for (index, offset) in offsets.iter().enumerate() {
            let send_at = clock.wall_deadline(SyncTime::from_unix_millis(
                mark.unix_millis() - MINUTE_MS + i64::from(*offset) * 1_000,
            ));
            advance_quietly(&clock, &mut [&mut waits], send_at).await;
            let id = request(minute, index);
            let sent = calls
                .submit(
                    caller.clone(),
                    SubmissionPayload::SendMessage {
                        request: id.clone(),
                        message: SendMessageRequest {
                            to: session.clone(),
                            body: PostText::try_from("V3 hour of sends".to_owned()).unwrap(),
                            delivery: MessageDelivery::Auto,
                            reply_to: None,
                        },
                    },
                )
                .await;
            let Submission::InOutbox(receipt) = sent else {
                panic!("minute {minute}: a send must enter the outbox: {sent:?}");
            };
            named_marks.insert(id, receipt.flush_at);
        }
        if let Some(current) = admitted.borrow().as_ref() {
            anchor = current.clock_anchor;
        }
        let wake = wake_for_mark(anchor, mark, jitter.jitter_millis(mark));
        advance_quietly(&clock, &mut [&mut waits], wake).await;
        let window_end = SyncTime::from_unix_millis(mark.unix_millis() + WINDOW_MS + 500);
        while answered.len() < named_marks.len() && clock.now() < window_end {
            let step_to = clock.monotonic_now().after(STEP);
            let mut drivers = [&mut waits];
            tokio::select! {
                biased;
                flush = next_flush(&mut events) => {
                    for answer in &flush.answered {
                        assert!(
                            matches!(answer.reply, ReplyPayload::Mail(CentralMailResult::Done(_))),
                            "{answer:?}"
                        );
                        answered.insert(answer.request.clone());
                    }
                }
                () = advance_quietly(&clock, &mut drivers, step_to) => {}
            }
        }
    }

    // Assert
    let frames = recorder
        .frames
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let sent: BTreeSet<RequestId> = named_marks.keys().cloned().collect();
    assert_eq!(answered, sent, "every write was answered");
    // A frame custody handed over after its window is refused by the driver's send fence before
    // any byte leaves (`left: false`); its writes go at a later mark. Only frames that reached
    // the socket started on the wire, so the window is checked on those.
    let mut left_marks = BTreeSet::new();
    for frame in frames.iter().filter(|frame| frame.left) {
        let from_mark = (frame.started.unix_millis() - frame.mark()).abs();
        assert!(
            from_mark <= WINDOW_MS,
            "a frame started {from_mark} ms from a minute mark: {frame:?}"
        );
        for write in &frame.writes {
            assert!(
                frame.mark() >= named_marks[write].unix_millis(),
                "{write} left before the mark its receipt named: {frame:?}"
            );
        }
        assert!(
            left_marks.insert(frame.mark()),
            "a second frame left at one mark; pending writes leave together: {frame:?}"
        );
    }
    let left: BTreeSet<&RequestId> = frames
        .iter()
        .filter(|frame| frame.left)
        .flat_map(|frame| &frame.writes)
        .collect();
    assert_eq!(left.len(), sent.len(), "every write left in a frame");
    assert!(
        clock.now().unix_millis() - first_mark.unix_millis() >= i64::from(MARKS - 1) * MINUTE_MS,
        "the journey covered the full hour"
    );
    group.request_stop();
    group.join().await.unwrap();
    drop(recorder);
    journey.close().await;
}
