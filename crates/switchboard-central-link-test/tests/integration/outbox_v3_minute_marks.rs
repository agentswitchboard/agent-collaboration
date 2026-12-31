//! V3 / R6 against a real Tokio Central: over an hour of sends on the injected clock, every
//! frame that carries outbox writes is written to the socket within three seconds of a minute
//! mark, no write leaves before the mark its receipt named, and one frame a mark carries every
//! write waiting.
//!
//! The Mac's real link driver, custody and SQLite store run against in-process Central. The
//! driver dials through a socket that decodes each WebSocket frame as the driver writes it to
//! TCP and stamps it with the injected clock at that write, so the times checked are transport
//! writes, not hand-offs to the driver's lane. A frame the driver's send fence refuses never
//! reaches the socket and is never recorded. The clock moves to custody's own wake for each
//! mark, only while the link driver is parked on time, and holds there until that mark's writes
//! have reached the socket; it then moves in quarter seconds while their answers, or a renewal
//! or redial on this clock, need time.
#![expect(
    clippy::panic,
    reason = "The journey reports the exact unexpected custody or wire outcome."
)]

use router_clock::ClockNow as _;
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
use central_link_protocol::{DataFrame, FrameDirection, LinkFrame, ReplyPayload, decode_text};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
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
use tungstenite::Message;
use workspace_ids::{MachineId, RequestId, SessionRef};
use workspace_model::{
    Caller, PostText,
    central_mail::{CentralMailResult, MessageDelivery, SendMessageRequest},
};

use super::{
    custody_journey::{CustodyJourney, KnownDeliverySession},
    quiet_link_clock::advance_quietly,
    simulated_link::{
        central_receive::{ObservedSocketFrame, SocketFrameTrace},
        simulation_clock::ObservedClock,
    },
};

const MARKS: u16 = 60;
const DRAIN_MARKS: u16 = 3;
const MINUTE_MS: i64 = 60_000;
const WINDOW_MS: i64 = 3_000;
const STEP: Duration = Duration::from_millis(250);

/// The driver's lane, noting every write custody hands it. It only says what custody chose to
/// send; when a frame left is read from the socket trace.
struct HandedWrites {
    lane: LinkLaneHandle,
    handed: Mutex<BTreeSet<RequestId>>,
}

type Pending<'lane, T> = Pin<Box<dyn Future<Output = T> + Send + 'lane>>;

impl HandedWrites {
    fn handed(&self) -> BTreeSet<RequestId> {
        self.handed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ReadyLinkLane for HandedWrites {
    fn watch_admitted(&self) -> watch::Receiver<Option<AdmittedConnection>> {
        self.lane.watch_admitted()
    }

    fn watch_registered(&self) -> watch::Receiver<Option<RegisteredConnection>> {
        self.lane.watch_registered()
    }

    fn submit_write_batch(&self, command: WriteBatchCommand) -> Pending<'_, WriteBatchDisposition> {
        self.handed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(
                command
                    .requests
                    .requests()
                    .iter()
                    .filter_map(|request| request.payload().write_request_id().cloned()),
            );
        self.lane.submit_write_batch(command)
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

/// One frame of outbox writes as the driver wrote it to the TCP socket.
#[derive(Debug)]
struct WireWrite {
    /// When the driver wrote the frame, in milliseconds after the first mark.
    written_ms: i64,
    writes: Vec<RequestId>,
}

impl WireWrite {
    /// The minute mark nearest the write, in milliseconds after the first mark.
    fn mark_ms(&self) -> i64 {
        (self.written_ms + MINUTE_MS / 2).div_euclid(MINUTE_MS) * MINUTE_MS
    }
}

fn millis_after(at: ClockInstant, base: ClockInstant) -> i64 {
    if at >= base {
        i64::try_from(at.saturating_duration_since(base).as_millis()).unwrap()
    } else {
        -i64::try_from(base.saturating_duration_since(at).as_millis()).unwrap()
    }
}

/// Each write batch among the driver's socket writes: when it was written, and its writes.
fn batch_frames(frames: &[ObservedSocketFrame]) -> Vec<(ClockInstant, Vec<RequestId>)> {
    frames
        .iter()
        .filter_map(|frame| {
            let Message::Text(text) = &frame.message else {
                return None;
            };
            let LinkFrame::Data(DataFrame::Batch { requests }) =
                decode_text(text.as_str(), FrameDirection::ToCentral).unwrap()
            else {
                return None;
            };
            let writes = requests
                .requests()
                .iter()
                .filter_map(|request| request.payload().write_request_id().cloned())
                .collect();
            Some((frame.at, writes))
        })
        .collect()
}

/// Every write batch in the driver's socket writes, timed from the first mark.
fn wire_writes(trace: &SocketFrameTrace, first_mark: ClockInstant) -> Vec<WireWrite> {
    batch_frames(&trace.snapshot())
        .into_iter()
        .map(|(at, writes)| WireWrite {
            written_ms: millis_after(at, first_mark),
            writes,
        })
        .collect()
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
    let written = SocketFrameTrace::default();
    let journey = CustodyJourney::start_traced(clock.clone(), Some(written.clone())).await;
    let machine: MachineId = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
    let session = SessionRef {
        machine_id: machine.clone(),
        session_id: "v3-r6-session".parse().unwrap(),
    };
    let caller = Caller::Session(session.clone());
    let jitter = Arc::new(MachineFlushJitter::new(&machine));
    let database = journey.central.root_path().join("v3-r6.sqlite");
    // Custody's own view of the shared clock, so the journey sees only custody's timers.
    let custody_clock = Arc::new(ObservedClock::new(clock.clone()));
    let lane = Arc::new(HandedWrites {
        lane: journey.lane.clone(),
        handed: Mutex::default(),
    });
    let custody = CustodyLink::new(
        lane.clone(),
        custody_clock.clone(),
        jitter.clone(),
        OutboxWork::new(
            Box::new(MachineLocalOutbox::new(
                MachineLocalStore::open(&database).await.unwrap(),
            )),
            custody_clock.clone(),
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
            custody_clock.clone(),
        ),
    );
    let (sink, mut events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(RecordCustody(sink)));
    let first_mark = next_mark_after(next_mark_after(clock.now()));
    let first_mark_at = clock.wall_deadline(first_mark);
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
        let before_wake = custody_clock.checkpoint();
        advance_quietly(&clock, &mut [&mut waits], wake).await;
        // The clock holds at custody's wake until its write turn for this mark is over and
        // whatever it handed the driver has reached the socket: building and writing a frame is
        // SQLite and socket work, not time. Moving time while custody still builds its frame
        // would carry it past the send fence on a slow host, and the test, not custody, would
        // make the frame late. A custody that declines to write lets the journey move on, and
        // the assertions below report the write that never left on its mark.
        let due: BTreeSet<RequestId> = named_marks
            .iter()
            .filter(|(id, named)| **named <= mark && !answered.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        if !due.is_empty() {
            // Custody's wake elapsed, then custody parked again: its turn has run (the test's
            // runtime is single-threaded, so no turn is observed half done).
            custody_clock
                .observe(before_wake, |poll| poll.elapsed && poll.deadline == wake)
                .await;
            custody_clock.next_active_deadline().await;
            let handed: BTreeSet<RequestId> = lane.handed().intersection(&due).cloned().collect();
            written
                .wait_for(|frames| {
                    let on_wire: BTreeSet<RequestId> = batch_frames(frames)
                        .into_iter()
                        .flat_map(|(_, writes)| writes)
                        .collect();
                    handed.is_subset(&on_wire)
                })
                .await;
        }
        // The frame has left; its answers, and any retry the link needs, may take time.
        let window_end = SyncTime::from_unix_millis(mark.unix_millis() + WINDOW_MS + 500);
        while answered.len() < named_marks.len() && clock.now() < window_end {
            let step_to = clock.monotonic_now().after(STEP);
            let mut drivers = [&mut waits];
            tokio::select! {
                biased;
                flush = next_flush(&mut events) => {
                    for answer in flush.answered {
                        assert!(
                            matches!(answer.reply, ReplyPayload::Mail(CentralMailResult::Done(_))),
                            "{answer:?}"
                        );
                        answered.insert(answer.request);
                    }
                }
                () = advance_quietly(&clock, &mut drivers, step_to) => {}
            }
        }
    }

    // Assert
    let frames = wire_writes(&written, first_mark_at);
    let sent: BTreeSet<RequestId> = named_marks.keys().cloned().collect();
    assert!(!frames.is_empty(), "the socket trace saw the write frames");
    let mut written_marks = BTreeSet::new();
    for frame in &frames {
        let from_mark = (frame.written_ms - frame.mark_ms()).abs();
        assert!(
            from_mark <= WINDOW_MS,
            "a write frame was written to the socket {from_mark} ms from a minute mark: {frame:?}"
        );
        for write in &frame.writes {
            let named = named_marks[write].unix_millis() - first_mark.unix_millis();
            assert!(
                frame.mark_ms() >= named,
                "{write} left before the mark its receipt named: {frame:?}"
            );
        }
        assert!(
            written_marks.insert(frame.mark_ms()),
            "a second frame left at one mark; pending writes leave together: {frame:?}"
        );
    }
    let left: BTreeSet<RequestId> = frames
        .iter()
        .flat_map(|frame| frame.writes.iter().cloned())
        .collect();
    assert_eq!(left, sent, "every write reached the socket in a frame");
    assert_eq!(answered, sent, "every write was answered");
    assert!(
        clock.now().unix_millis() - first_mark.unix_millis() >= i64::from(MARKS - 1) * MINUTE_MS,
        "the journey covered the full hour"
    );
    group.request_stop();
    group.join().await.unwrap();
    journey.close().await;
}
