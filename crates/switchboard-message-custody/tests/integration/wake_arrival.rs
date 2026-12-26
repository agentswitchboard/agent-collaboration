//! A fired wake that Central offers as system mail is kept, handed over and receipted like a notice.
#![expect(
    clippy::unwrap_used,
    reason = "Integration fixtures fail at the unexpected peer command or fixture input."
)]

use central_link_client::{
    InvalidDeliveryOffer, LinkLaneDisposition, LinkLaneEvent, ValidatedDeliveryOffer,
};
use central_link_protocol::{DeliveryMessage, Receipt, ReceiptKind, ReceiptResult};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use switchboard_machine_core_store::{
    InboxDecision, InboxRefusalReason, InboxStore, MachineLocalStore,
};
use switchboard_message_custody::{
    custody_link::CustodyLinkObservation,
    custody_task::{CustodyTaskEvent, custody_task},
    receipt_delivery::ReceiptFrameOutcome,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use tokio::sync::mpsc;
use workspace_ids::{MachineId, SessionId};
use workspace_model::{
    PostText, ResolvedSender,
    central_mail::{MessageBody, MessageRecord, MessageRefusal, MessageSender, MessageState},
};

use super::{custody_task::ObserveTask, inbox_custody::recipient_session};

const START_MS: i64 = 1_763_380_800_000;
const WAKE_MESSAGE: &str = "019f0000-0000-7000-8000-0000000000a1";
const WAKE_ID: &str = "019f0000-0000-7000-8000-0000000000a2";
const AUTOMATION_MESSAGE: &str = "019f0000-0000-7000-8000-0000000000a3";
const AUTOMATION_ID: &str = "019f0000-0000-7000-8000-0000000000a4";

fn system_record(message_id: &str, body: MessageBody, clock: &ManualClock) -> MessageRecord {
    MessageRecord {
        message_id: message_id.parse().unwrap(),
        sender: MessageSender::Central,
        target: recipient_session(),
        body,
        state: MessageState::Queued,
        source: None,
        created_at: clock.utc_now(),
        updated_at: clock.utc_now(),
    }
}

pub(super) fn wake_record(clock: &ManualClock) -> MessageRecord {
    system_record(
        WAKE_MESSAGE,
        MessageBody::Wake {
            wake_id: WAKE_ID.parse().unwrap(),
            text: PostText::try_from("check the build".to_owned()).unwrap(),
            delivery: None,
            generation_guard: None,
        },
        clock,
    )
}

fn wake_offer(clock: &ManualClock) -> ValidatedDeliveryOffer {
    ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(wake_record(clock))), None)
        .unwrap()
}

#[tokio::test]
async fn an_offered_wake_is_kept_handed_over_and_receipted_without_an_invalid_offer() {
    let (_root, mut custody, lane, clock) = super::batch_limits::limits_fixture().await;
    let session = recipient_session();
    let admitted = lane.admitted.borrow().clone().unwrap();
    let offered = wake_record(&clock);
    lane.push_event(LinkLaneEvent::Deliver {
        arrived_at: clock.utc_now(),
        connection: admitted.connection.clone(),
        offer: ValidatedDeliveryOffer::new(
            Box::new(DeliveryMessage::System(offered.clone())),
            None,
        )
        .unwrap(),
        sender: ResolvedSender::Central {},
    });

    assert_eq!(
        custody.observe_next_event().await.unwrap(),
        CustodyLinkObservation::Delivery {
            connection: admitted.connection.clone(),
            result: InboxOfferResult::Recorded {
                decision: InboxDecision::Accepted
            },
        },
        "the custody consumer keeps the wake instead of refusing it as an invalid offer"
    );
    let sent = lane.watch_receipt_commands();
    let (observed, mut events) = mpsc::unbounded_channel();
    let (calls, group) = custody_task(custody, Arc::new(ObserveTask(observed)));
    assert_eq!(
        calls.waiting_for_session(session.clone()).await.unwrap(),
        std::slice::from_ref(&offered),
        "the kept wake is waiting for its session"
    );

    clock.advance(Duration::from_secs(20)).unwrap();
    assert_eq!(
        match events.recv().await.unwrap() {
            CustodyTaskEvent::Receipt(outcome) => outcome,
            other => panic!("expected a scheduled receipt completion, got {other:?}"),
        },
        ReceiptFrameOutcome::Confirmed {
            results: vec![ReceiptResult::Recorded]
        },
    );
    {
        let sent = sent.borrow();
        let [(_, command)] = sent.as_slice() else {
            panic!("expected one scheduled receipt, got {sent:?}");
        };
        assert_eq!(command.connection, admitted.connection);
        let receipts: Vec<Receipt> = command.receipts.clone().into();
        assert!(
            matches!(receipts.as_slice(), [Receipt {
                message_id,
                kind: ReceiptKind::Delivered { .. },
                ..
            }] if message_id.as_str() == WAKE_MESSAGE),
            "the wake is receipted to Central as delivered: {receipts:?}"
        );
    }
    assert_eq!(
        calls.waiting_for_session(session).await.unwrap(),
        std::slice::from_ref(&offered),
        "a confirmed receipt does not hand the wake to the session"
    );
    group.request_stop();
    group.join().await.unwrap();
}

struct UnknownRecipient;

impl RecipientSessionDirectory for UnknownRecipient {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(std::future::ready(RecipientSessionAnswer::UnknownSession))
    }
}

#[tokio::test]
async fn a_wake_for_an_unknown_session_is_receipted_refused_and_never_waits() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(START_MS)).unwrap());
    let machine: MachineId = recipient_session().machine_id;
    let mut inbox = RecipientInbox::new(
        InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
                .await
                .unwrap(),
        ),
        machine.clone(),
        Arc::new(UnknownRecipient),
        clock.clone(),
    );

    assert_eq!(
        inbox
            .receive_offer(wake_offer(&clock), clock.utc_now())
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Refused {
                reason: InboxRefusalReason::UnknownSession
            }
        }
    );
    assert!(
        inbox
            .waiting_for_session(&recipient_session())
            .await
            .unwrap()
            .is_empty()
    );
    let mut client = central_link_client::LinkClient::new(machine, clock.clone());
    let Some(central_link_client::ClientAction::Connect { attempt }) = client.poll_time() else {
        panic!("fixture client must supply a connection identity");
    };
    let frame = inbox.prepare_receipts(&attempt).await.unwrap().unwrap();
    let command = frame.command(ClockInstant::ZERO.after(Duration::from_secs(30)));
    let receipts: Vec<Receipt> = command.receipts.into();
    assert!(
        matches!(receipts.as_slice(), [Receipt {
            message_id,
            kind: ReceiptKind::Refused { reason: MessageRefusal::UnknownSession },
            ..
        }] if message_id.as_str() == WAKE_MESSAGE),
        "{receipts:?}"
    );
    assert_eq!(
        inbox
            .settle_receipts(
                frame,
                Some(&attempt),
                LinkLaneDisposition::Answered {
                    accepted_at: clock.monotonic_now(),
                    reply: central_link_client::CorrelatedReceiptResults {
                        correlation_id: command.correlation_id,
                        results: vec![ReceiptResult::Recorded],
                    },
                },
            )
            .await
            .unwrap(),
        ReceiptFrameOutcome::Confirmed {
            results: vec![ReceiptResult::Recorded]
        }
    );
}

#[test]
fn an_automation_offer_stays_refused_at_the_link_boundary() {
    let clock = ManualClock::starting_at(SyncTime::from_unix_millis(START_MS)).unwrap();
    let automation = system_record(
        AUTOMATION_MESSAGE,
        MessageBody::Automation {
            automation_id: AUTOMATION_ID.parse().unwrap(),
            text: PostText::try_from("run the report".to_owned()).unwrap(),
        },
        &clock,
    );
    assert_eq!(
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(automation)), None),
        Err(InvalidDeliveryOffer::WrongKindOrTime)
    );
    assert_eq!(
        ValidatedDeliveryOffer::new(
            Box::new(DeliveryMessage::System(wake_record(&clock))),
            Some(central_link_protocol::TimeLeft::try_from(1).unwrap()),
        ),
        Err(InvalidDeliveryOffer::WrongKindOrTime)
    );
}
