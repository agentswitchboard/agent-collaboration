//! Follow a kept wake from its link offer through the harness port and final receipt.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Fixture failure must fail the integration case."
)]

use std::{sync::Arc, time::Duration};

use central_link_client::{LinkLaneEvent, ValidatedDeliveryOffer};
use central_link_protocol::{DeliveryMessage, Receipt, ReceiptKind, ReceiptResult};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::Clock;
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore, WakeHandoff,
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::{CustodyRunGroup, CustodyTaskEvent, CustodyTaskHandle, custody_task},
    flush_marks::next_mark_after,
    receipt_delivery::ReceiptFrameOutcome,
    wake_handover::{
        WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverOutcome,
        WakeHandoverUncertain,
    },
};
use tokio::sync::{mpsc, oneshot};
use workspace_ids::{CentralSessionId, MessageId};
use workspace_model::{
    PostText, ResolvedSender,
    central_mail::{MessageBody, MessageDelivery, MessageRecord, MessageRefusal},
};

use super::{
    batch_limits::{custody_with_store, limits_fixture},
    batch_replay::ScriptedBatchLane,
    custody_task::ObserveTask,
    inbox_custody::recipient_session,
};

const WAKE_MESSAGE: &str = "019f0000-0000-7000-8000-0000000000a1";
const NEXT_MESSAGE: &str = "019f0000-0000-7000-8000-0000000000a2";
const WAKE_ID: &str = "019f0000-0000-7000-8000-0000000000a3";
const GENERATION: &str = "019f0000-0000-7000-8000-0000000000a4";
const DIFFERENT_GENERATION: &str = "019f0000-0000-7000-8000-0000000000a5";

struct OfferedToHarness {
    request: WakeDeliveryRequest,
    complete: oneshot::Sender<Result<WakeHandoverOutcome, WakeHandoverUncertain>>,
}

struct HarnessGate(mpsc::UnboundedSender<OfferedToHarness>);

impl WakeDeliveryPort for HarnessGate {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let (complete, outcome) = oneshot::channel();
            self.0.send(OfferedToHarness { request, complete }).unwrap();
            outcome.await.unwrap()
        })
    }
}

struct Fixture {
    root: tempfile::TempDir,
    inbox: InboxStore,
    clock: Arc<ManualClock>,
    lane: Arc<ScriptedBatchLane>,
    offers: mpsc::UnboundedReceiver<OfferedToHarness>,
    events: mpsc::UnboundedReceiver<CustodyTaskEvent>,
    _calls: CustodyTaskHandle,
    group: CustodyRunGroup,
}

impl Fixture {
    async fn start() -> Self {
        let (root, mut custody, lane, clock) = limits_fixture().await;
        let inbox = InboxStore::new(
            MachineLocalStore::open(&root.path().join(MACHINE_LOCAL_DATABASE))
                .await
                .unwrap(),
        );
        let offer = queue_wake(&lane, &clock, WAKE_MESSAGE, Some(MessageDelivery::Steer));
        custody.observe_next_event().await.unwrap();
        let fixture = Self::start_task(root, inbox, custody, lane, clock);
        assert_eq!(
            fixture
                ._calls
                .waiting_for_session(recipient_session())
                .await
                .unwrap(),
            [offer],
        );
        fixture
    }

    fn start_task(
        root: tempfile::TempDir,
        inbox: InboxStore,
        custody: CustodyLink,
        lane: Arc<ScriptedBatchLane>,
        clock: Arc<ManualClock>,
    ) -> Self {
        let (outgoing, offers) = mpsc::unbounded_channel();
        let (events_sink, events) = mpsc::unbounded_channel();
        let (calls, group) = custody_task(
            custody.with_wake_delivery_port(Arc::new(HarnessGate(outgoing))),
            Arc::new(ObserveTask(events_sink)),
        );
        Self {
            root,
            inbox,
            clock,
            lane,
            offers,
            events,
            _calls: calls,
            group,
        }
    }

    async fn confirmed_frame(&mut self, index: usize) -> Vec<Receipt> {
        loop {
            match self.events.recv().await.unwrap() {
                CustodyTaskEvent::Receipt(ReceiptFrameOutcome::Confirmed { results }) => {
                    // The lane records the submitted frame before returning its answer.
                    let sent = self.lane.watch_receipt_commands();
                    let frame: Vec<Receipt> =
                        sent.borrow().get(index).unwrap().1.receipts.clone().into();
                    assert_eq!(results, vec![ReceiptResult::Recorded; frame.len()]);
                    return frame;
                }
                CustodyTaskEvent::Failed(error) => panic!("custody failed: {error:?}"),
                CustodyTaskEvent::Flush(_) | CustodyTaskEvent::Operator(_) => {}
                CustodyTaskEvent::Receipt(other) => panic!("unexpected receipt: {other:?}"),
            }
        }
    }

    async fn confirm_receipt(&mut self, index: usize, kind: ReceiptKind) {
        assert_eq!(
            self.confirmed_frame(index).await,
            [Receipt {
                message_id: WAKE_MESSAGE.parse().unwrap(),
                kind,
                target_generation: None,
            }]
        );
    }

    async fn wait_for_state(&mut self, message_id: &MessageId, expected: WakeHandoff) {
        loop {
            let state = tokio::select! {
                biased;
                () = self.group.admission_stopped() => panic!("custody stopped before {expected:?}"),
                state = stored_handoff(&mut self.inbox, message_id) => state,
            };
            if state == Some(expected) {
                return;
            }
            assert!(matches!(state, None | Some(WakeHandoff::Writing { .. })));
            tokio::task::yield_now().await;
        }
    }

    async fn restart_with_claim(self, message_id: &MessageId, claim: WakeHandoff) -> Self {
        self.group.request_stop();
        self.group.join().await.unwrap();
        let Self {
            root,
            inbox,
            clock,
            lane,
            ..
        } = self;
        drop(inbox);

        // Start the new receipt pump outside the old mark's send window.
        clock.advance(Duration::from_secs(10)).unwrap();
        let database = root.path().join(MACHINE_LOCAL_DATABASE);
        let mut reopened = InboxStore::new(MachineLocalStore::open(&database).await.unwrap());
        assert_eq!(stored_handoff(&mut reopened, message_id).await, Some(claim));
        let custody = custody_with_store(
            &database,
            lane.clone(),
            clock.clone(),
            clock.clone(),
            recipient_session().machine_id,
        )
        .await;
        Self::start_task(root, reopened, custody, lane, clock)
    }

    fn advance_to_next_mark(&self) {
        self.clock
            .advance_to(next_mark_after(self.clock.now()))
            .unwrap();
    }

    async fn stop(self) {
        self.group.request_stop();
        self.group.join().await.unwrap();
    }
}

async fn stored_handoff(inbox: &mut InboxStore, message_id: &MessageId) -> Option<WakeHandoff> {
    let scan = inbox.scan_wake_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty(), "{:?}", scan.corrupt_rows);
    scan.healthy
        .into_iter()
        .find(|row| &row.message_id == message_id)
        .map(|row| row.handoff)
}

fn queue_wake(
    lane: &ScriptedBatchLane,
    clock: &ManualClock,
    message_id: &str,
    delivery: Option<MessageDelivery>,
) -> MessageRecord {
    let message = MessageRecord::queued_central(
        message_id.parse().unwrap(),
        recipient_session(),
        MessageBody::Wake {
            wake_id: WAKE_ID.parse().unwrap(),
            text: PostText::try_from("check the build".to_owned()).unwrap(),
            delivery,
            generation_guard: delivery.map(|_| GENERATION.parse().unwrap()),
        },
        clock.utc_now(),
    );
    let admitted = lane.admitted.borrow().clone().unwrap();
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection: admitted.connection,
        offer: ValidatedDeliveryOffer::new(
            Box::new(DeliveryMessage::System(message.clone())),
            None,
        )
        .unwrap(),
        sender: ResolvedSender::Central {},
    });
    message
}

async fn first_handover(fixture: &mut Fixture) -> OfferedToHarness {
    let arrived_at = fixture.clock.utc_now();
    fixture.advance_to_next_mark();
    let offered = fixture.offers.recv().await.unwrap();
    assert_eq!(
        offered.request,
        WakeDeliveryRequest {
            message_id: WAKE_MESSAGE.parse().unwrap(),
            wake_id: WAKE_ID.parse().unwrap(),
            target: recipient_session(),
            text: PostText::try_from("check the build".to_owned()).unwrap(),
            delivery: MessageDelivery::Steer,
            generation_guard: Some(GENERATION.parse().unwrap()),
        }
    );
    fixture
        .confirm_receipt(0, ReceiptKind::Delivered { arrived_at })
        .await;
    offered
}

async fn final_handover(
    mut fixture: Fixture,
    offered: OfferedToHarness,
    outcome: WakeHandoverOutcome,
    owed: WakeHandoff,
    receipt: ReceiptKind,
) {
    let message_id = offered.request.message_id;
    offered.complete.send(Ok(outcome)).unwrap();
    fixture.wait_for_state(&message_id, owed).await;

    let next_delivery = visit_next_wake(&mut fixture).await;
    let frame = fixture.confirmed_frame(1).await;
    assert_eq!(frame.len(), 2);
    assert!(frame.contains(&next_delivery));
    assert!(frame.contains(&Receipt {
        message_id: message_id.clone(),
        kind: receipt,
        target_generation: None,
    }));
    assert!(matches!(
        stored_handoff(&mut fixture.inbox, &message_id).await,
        Some(
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Recorded,
                ..
            } | WakeHandoff::Refused {
                receipt: HandoffReceiptState::Recorded,
                ..
            }
        )
    ));
    fixture.stop().await;
}

async fn queue_next_wake(fixture: &mut Fixture) -> Receipt {
    let arrived_at = fixture.clock.utc_now();
    let next_message = queue_wake(&fixture.lane, &fixture.clock, NEXT_MESSAGE, None);
    fixture
        .wait_for_state(&next_message.message_id, WakeHandoff::Waiting)
        .await;
    Receipt {
        message_id: next_message.message_id,
        kind: ReceiptKind::Delivered { arrived_at },
        target_generation: None,
    }
}

async fn visit_next_wake(fixture: &mut Fixture) -> Receipt {
    // The second wake witnesses progress on the next pass. Arrival order makes
    // a repeat of the first wake visible before the second one can be offered.
    let next_delivery = queue_next_wake(fixture).await;
    fixture.advance_to_next_mark();
    let next = fixture.offers.recv().await.unwrap();
    assert_eq!(next.request.message_id, next_delivery.message_id);
    assert_eq!(next.request.delivery, MessageDelivery::Auto);
    assert_eq!(next.request.generation_guard, None);
    next.complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    next_delivery
}

#[tokio::test]
async fn kept_guarded_steer_is_seen_once_after_the_harness_accepts() {
    let mut fixture = Fixture::start().await;
    let offered = first_handover(&mut fixture).await;
    let accepted_at = fixture.clock.utc_now();
    final_handover(
        fixture,
        offered,
        WakeHandoverOutcome::Accepted { accepted_at },
        WakeHandoff::Seen {
            completed_at: accepted_at,
            receipt: HandoffReceiptState::Owed,
        },
        ReceiptKind::Seen {
            completed_at: accepted_at,
        },
    )
    .await;
}

async fn refused_handover(fixture: Fixture, offered: OfferedToHarness, reason: MessageRefusal) {
    final_handover(
        fixture,
        offered,
        WakeHandoverOutcome::Refused(reason),
        WakeHandoff::Refused {
            reason,
            receipt: HandoffReceiptState::Owed,
        },
        ReceiptKind::Refused { reason },
    )
    .await;
}

#[tokio::test]
async fn a_harness_that_cannot_steer_refuses_after_delivered() {
    let mut fixture = Fixture::start().await;
    let offered = first_handover(&mut fixture).await;
    refused_handover(fixture, offered, MessageRefusal::CannotSteer).await;
}

#[tokio::test]
async fn a_port_refusal_for_the_wrong_generation_is_sent_after_delivered() {
    let mut fixture = Fixture::start().await;
    let offered = first_handover(&mut fixture).await;
    let active: CentralSessionId = DIFFERENT_GENERATION.parse().unwrap();
    assert_ne!(offered.request.generation_guard.as_ref(), Some(&active));
    refused_handover(fixture, offered, MessageRefusal::UnknownSession).await;
}

#[tokio::test]
async fn a_definite_deferral_waits_for_the_next_mark_without_a_final_receipt() {
    let mut fixture = Fixture::start().await;
    let first = first_handover(&mut fixture).await;
    first
        .complete
        .send(Ok(WakeHandoverOutcome::Deferred))
        .unwrap();
    fixture
        .wait_for_state(&first.request.message_id, WakeHandoff::Waiting)
        .await;
    let next_delivery = queue_next_wake(&mut fixture).await;
    fixture.advance_to_next_mark();
    let retried = fixture.offers.recv().await.unwrap();
    assert_eq!(retried.request, first.request);

    // The second wake's Delivered receipt witnesses the receipt turn while the
    // retried handover is still pending.
    assert_eq!(
        fixture.confirmed_frame(1).await,
        std::slice::from_ref(&next_delivery)
    );
    let accepted_at = fixture.clock.utc_now();
    retried
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted { accepted_at }))
        .unwrap();
    let next = fixture.offers.recv().await.unwrap();
    assert_eq!(next.request.message_id, next_delivery.message_id);
    next.complete.send(Err(WakeHandoverUncertain)).unwrap();
    fixture
        .wait_for_state(
            &next.request.message_id,
            WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
    fixture
        .wait_for_state(
            &retried.request.message_id,
            WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
    fixture.advance_to_next_mark();
    let frame = fixture.confirmed_frame(2).await;
    assert_eq!(frame.len(), 2);
    assert!(frame.contains(&Receipt {
        message_id: retried.request.message_id,
        kind: ReceiptKind::Seen {
            completed_at: accepted_at
        },
        target_generation: None,
    }));
    assert!(frame.contains(&Receipt {
        message_id: next.request.message_id,
        kind: ReceiptKind::NotKnown {},
        target_generation: None,
    }));
    fixture.stop().await;
}

#[tokio::test]
async fn an_uncertain_handover_is_not_known_and_is_not_offered_again() {
    let mut fixture = Fixture::start().await;
    let offered = first_handover(&mut fixture).await;
    let message_id = offered.request.message_id;

    offered.complete.send(Err(WakeHandoverUncertain)).unwrap();
    assert_not_known_on_next_mark(fixture, &message_id).await;
}

#[tokio::test]
async fn restart_recovers_an_open_claim_as_not_known_without_offering_it_again() {
    let mut fixture = Fixture::start().await;
    let offered = first_handover(&mut fixture).await;
    let message_id = &offered.request.message_id;
    let claim = stored_handoff(&mut fixture.inbox, message_id)
        .await
        .unwrap();
    assert!(matches!(claim, WakeHandoff::Writing { .. }));

    // Keep the port future pending while custody stops, then reopen its database.
    let restarted = fixture.restart_with_claim(message_id, claim).await;
    assert!(offered.complete.is_closed());
    assert_not_known_on_next_mark(restarted, message_id).await;
}

async fn assert_not_known_on_next_mark(mut fixture: Fixture, message_id: &MessageId) {
    fixture
        .wait_for_state(
            message_id,
            WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
    let next_delivery = visit_next_wake(&mut fixture).await;
    let frame = fixture.confirmed_frame(1).await;
    assert_eq!(frame.len(), 2);
    assert!(frame.contains(&next_delivery));
    assert!(frame.contains(&Receipt {
        message_id: message_id.clone(),
        kind: ReceiptKind::NotKnown {},
        target_generation: None,
    }));
    assert_eq!(
        stored_handoff(&mut fixture.inbox, message_id).await,
        Some(WakeHandoff::NotKnown {
            receipt: HandoffReceiptState::Recorded,
        }),
    );
    fixture.stop().await;
}

fn queue_wake_for(
    lane: &ScriptedBatchLane,
    clock: &ManualClock,
    message_id: &str,
    target: workspace_ids::SessionRef,
    delivery: Option<MessageDelivery>,
) -> MessageRecord {
    let message = MessageRecord::queued_central(
        message_id.parse().unwrap(),
        target,
        MessageBody::Wake {
            wake_id: WAKE_ID.parse().unwrap(),
            text: PostText::try_from("check the build".to_owned()).unwrap(),
            delivery,
            generation_guard: delivery.map(|_| GENERATION.parse().unwrap()),
        },
        clock.utc_now(),
    );
    let admitted = lane.admitted.borrow().clone().unwrap();
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection: admitted.connection,
        offer: ValidatedDeliveryOffer::new(
            Box::new(DeliveryMessage::System(message.clone())),
            None,
        )
        .unwrap(),
        sender: ResolvedSender::Central {},
    });
    message
}

#[tokio::test]
async fn a_slow_forty_second_handover_for_one_session_is_not_cut_off_and_does_not_block_another_session()
 {
    let mut fixture = Fixture::start().await;
    let first_id: MessageId = WAKE_MESSAGE.parse().unwrap();
    let second_id: MessageId = NEXT_MESSAGE.parse().unwrap();
    let second_target = workspace_ids::SessionRef {
        machine_id: recipient_session().machine_id,
        session_id: "second-session".parse().unwrap(),
    };
    let _second_offer = queue_wake_for(
        &fixture.lane,
        &fixture.clock,
        NEXT_MESSAGE,
        second_target,
        None,
    );
    fixture
        .wait_for_state(&second_id, WakeHandoff::Waiting)
        .await;

    fixture.advance_to_next_mark();
    let first_offer = fixture.offers.recv().await.unwrap();
    fixture.clock.advance(Duration::from_secs(40)).unwrap();
    let second_offer = fixture.offers.recv().await.unwrap();

    let (slow, fast) = if first_offer.request.message_id == first_id {
        (first_offer, second_offer)
    } else {
        (second_offer, first_offer)
    };
    assert_eq!(slow.request.message_id, first_id);
    assert_eq!(fast.request.message_id, second_id);

    let accepted_at = fixture.clock.utc_now();
    fast.complete
        .send(Ok(WakeHandoverOutcome::Accepted { accepted_at }))
        .unwrap();
    fixture
        .wait_for_state(
            &second_id,
            WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;

    let slow_sent = slow
        .complete
        .send(Ok(WakeHandoverOutcome::Accepted { accepted_at }));
    if slow_sent.is_err() {
        let state = stored_handoff(&mut fixture.inbox, &first_id).await;
        let owed = fixture
            .inbox
            .owed_handoff_receipts()
            .await
            .unwrap()
            .healthy
            .into_iter()
            .any(|row| match row {
                switchboard_machine_core_store::InboxReceiptRow::Wake(wake) => {
                    wake.message_id == first_id
                }
                switchboard_machine_core_store::InboxReceiptRow::Direct(_)
                | switchboard_machine_core_store::InboxReceiptRow::Decision { .. } => false,
            });
        panic!(
            "40s wake handover was cut off before completion: stored={state:?}, owed_receipt={owed}"
        );
    }
    fixture
        .wait_for_state(
            &first_id,
            WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
    fixture.stop().await;
}
