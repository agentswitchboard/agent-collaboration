//! Messages R10 through this host's own alarm: the sender hears once after fifteen
//! minutes that the message still waits, Central keeps offering it, and the seventh
//! day ends it.
use super::*;
use crate::workspace_requests::engine_v2_support::assert_drain_parity;
use crate::workspace_requests::mail::direct_receipt_sequences::{
    apply_fixture_receipt, queue_direct,
};
use fleet_contracts::mail_link::MailReceiptSettlement;
use fleet_mail::message_deadline::{direct_receipt_mark, direct_still_waiting_mark};
use workspace_ids::MessageId;
use workspace_model::central_mail::{MessageBody, MessageOutcome, ReceiptKind};

/// Every outcome queued for the sender about `message`, oldest first.
async fn told(central: &Runtime, message: &MessageId) -> Vec<MessageOutcome> {
    let stored = central.statement_host().read(Statement {
        sql: "SELECT body FROM mail_messages WHERE message_kind='deliveryOutcome' AND json_extract(body,'$.messageId')=? ORDER BY created_at,message_id",
        args: vec![text(message)],
    }).await.unwrap();
    stored
        .rows
        .iter()
        .map(|row| {
            let [SqlValue::Text(body)] = row.as_slice() else {
                panic!("outcome encoding: {row:?}")
            };
            let MessageBody::DeliveryOutcome { outcome, .. } = serde_json::from_str(body).unwrap()
            else {
                panic!("outcome body: {body}")
            };
            outcome
        })
        .collect()
}

/// What the recipient's Mac is offered when it reconnects now.
async fn offered_on_reconnect(fixture: &Fixture, central: &Runtime, message: &MessageId) -> bool {
    let recipient = fresh_auth(&fixture.host, &fixture.caller);
    central
        .windowed_welcome_ids(&recipient.token)
        .await
        .unwrap()
        .expect("the fixture Mac keeps its admitted connection")
        .contains(message)
}

#[tokio::test]
async fn the_sender_hears_once_that_a_message_waits_and_once_that_it_ended() {
    for (number, delivered) in [(981_040, false), (981_041, true)] {
        // Arrange
        let fixture = Fixture::new().await;
        let central = runtime(&fixture).await;
        let sent_at = now(&fixture);
        let notice_mark = direct_still_waiting_mark(sent_at, sent_at).unwrap();
        let deadline_mark = direct_receipt_mark(sent_at, sent_at).unwrap();
        let message = queue_direct(&fixture, sent_at, number).await;
        if delivered {
            let receipt = ReceiptKind::Delivered {
                arrived_at: sent_at,
            };
            let settled = apply_fixture_receipt(&fixture, &central, &message, receipt).await;
            assert_eq!(settled, MailReceiptSettlement::Applied);
        }
        let arrived_at = delivered.then_some(sent_at);
        let waiting = MessageOutcome::StillWaiting {
            arrived_at,
            cutoff: sent_at + chrono::Duration::days(7),
        };

        // Act 1: the alarm fires at the fifteen-minute mark.
        retained_alarm_fires_at(&fixture, &central, notice_mark).await;

        // Assert: one notice, and an undelivered message is still offered.
        assert_eq!(told(&central, &message).await, [waiting]);
        assert_eq!(
            offered_on_reconnect(&fixture, &central, &message).await,
            !delivered
        );
        assert_drain_parity(&fixture).await;

        // Act 2: the unread notice expires after its own 24 hours; nothing repeats it.
        retained_alarm_fires_at(
            &fixture,
            &central,
            notice_mark + chrono::Duration::hours(24),
        )
        .await;
        assert_eq!(told(&central, &message).await, [waiting]);
        assert_eq!(
            offered_on_reconnect(&fixture, &central, &message).await,
            !delivered
        );

        // Act 3: the next alarm is the deadline mark.
        retained_alarm_fires_at(&fixture, &central, deadline_mark).await;

        // Assert: one ending, and no further offer.
        let ending = arrived_at.map_or(MessageOutcome::DeliveryNotConfirmed, |arrived_at| {
            MessageOutcome::DeliveredSeenNotConfirmed { arrived_at }
        });
        assert_eq!(told(&central, &message).await, [waiting, ending]);
        assert!(!offered_on_reconnect(&fixture, &central, &message).await);
        assert_drain_parity(&fixture).await;
        fixture.host.close().await;
    }
}

#[tokio::test]
async fn a_receipt_on_the_eighth_day_tells_only_the_ending_the_alarm_never_told() {
    // Arrange: Central's alarm never ran while both marks passed.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let sent_at = now(&fixture);
    let message = queue_direct(&fixture, sent_at, 981_042).await;
    let eighth_day = sent_at + chrono::Duration::days(8);
    set_now(&fixture, eighth_day);

    // Act
    let receipt = ReceiptKind::Seen {
        completed_at: eighth_day,
    };
    let settled = apply_fixture_receipt(&fixture, &central, &message, receipt).await;

    // Assert: no stale "still waiting", and later work adds nothing.
    assert_eq!(settled, MailReceiptSettlement::Applied);
    assert_eq!(
        told(&central, &message).await,
        [MessageOutcome::DeliveryNotConfirmed]
    );
    set_now(&fixture, eighth_day + chrono::Duration::minutes(5));
    central.after_event().await.unwrap();
    assert_eq!(
        told(&central, &message).await,
        [MessageOutcome::DeliveryNotConfirmed]
    );
    assert_drain_parity(&fixture).await;
    fixture.host.close().await;
}

#[tokio::test]
async fn a_refusal_after_the_notice_mark_tells_only_the_refusal() {
    // Arrange: the notice mark passed, but its alarm did not run yet.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let sent_at = now(&fixture);
    let message = queue_direct(&fixture, sent_at, 981_043).await;
    let late = direct_still_waiting_mark(sent_at, sent_at).unwrap() + chrono::Duration::seconds(1);
    set_now(&fixture, late);
    let reason = workspace_model::central_mail::MessageRefusal::UnknownSession;

    // Act
    let receipt = ReceiptKind::Refused { reason };
    let settled = apply_fixture_receipt(&fixture, &central, &message, receipt).await;

    // Assert
    assert_eq!(settled, MailReceiptSettlement::Applied);
    assert_eq!(
        told(&central, &message).await,
        [MessageOutcome::Refused { reason }]
    );
    assert_drain_parity(&fixture).await;
    fixture.host.close().await;
}
