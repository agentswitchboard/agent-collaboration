use super::*;
use crate::composition_test_store::{CompositionStore, FixedClock};
use central_link_protocol::{message_wait_rpc::ReportMessageWaits, wake_rpc::WakeSessionCall};
use workspace_model::{
    central_mail::{MessageSender, MessageStatus},
    message_wait::{MessageWaitReason, MessageWaitReport},
};

#[tokio::test]
async fn the_recipient_reports_without_an_alarm_and_only_the_proved_sender_reads() {
    let store = CompositionStore::open().await;
    let machine = store.machine().await;
    let (sender, secret) = store.register_session(&machine, "writer", 1, 1_000).await;
    let (other, other_secret) = store.register_session(&machine, "reader", 2, 1_000).await;
    let message: workspace_ids::MessageId = "019ac19f-aa00-7000-8000-00000000a1e0".parse().unwrap();
    let mut loan = store.loan().await;
    sqlx::query(
        "INSERT INTO mail_messages(message_id, sender, target_machine_id, target_session,
        message_kind, body, state, created_at, updated_at, cancel_due_at, sender_request_id,
        delivery_window_ends_at, delivered_arrived_at)
        VALUES (?1,?2,?3,?4,'direct',?5,'delivered',?6,?6,?7,?8,?7,?6)",
    )
    .bind(message.to_string())
    .bind(serde_json::to_string(&MessageSender::Actor(sender.as_str().parse().unwrap())).unwrap())
    .bind(machine.machine_id().to_string())
    .bind(serde_json::json!({"machineId":machine.machine_id(),"sessionId":"reader"}).to_string())
    .bind(r#"{"kind":"direct","body":"hello","delivery":"auto","replyTo":null}"#)
    .bind("1970-01-01T00:00:01.000Z")
    .bind("1970-01-01T00:15:00.000Z")
    .bind("019ac19f-aa00-7000-8000-00000000a1e1")
    .execute(loan.executor())
    .await
    .unwrap();
    let clock = Arc::new(FixedClock(60_000));
    let report = MessageWaitReport {
        message_id: message.clone(),
        reason: MessageWaitReason::NoWayIn,
        observed_at: "1970-01-01T00:01:00Z".parse().unwrap(),
    };
    let batch = ReportMessageWaits::new(vec![report]).unwrap();
    let result = apply_message_call(
        &mut loan,
        machine.clone(),
        MessageLinkCall::Report(batch),
        clock.clone(),
    )
    .await
    .unwrap();
    assert!(matches!(result, MessageApplied::Answered(_)));
    assert!(!loan.alarm_marked());
    loan.commit().await;
    assert_eq!(store.count("SELECT COUNT(*) FROM mail_messages").await, 1);

    for (id, proof, expected) in [
        (sender.clone(), other_secret.clone(), "refused"),
        (other, other_secret, "absent"),
        (sender, secret, "delivered"),
    ] {
        let mut loan = store.loan().await;
        let call = MessageLinkCall::Detail(WakeSessionCall {
            session_id: id,
            secret: proof,
            input: message.clone(),
        });
        let applied = apply_message_call(&mut loan, machine.clone(), call, clock.clone())
            .await
            .unwrap();
        match applied {
            MessageApplied::Refused(LinkCallRefusal::SessionProofNotAccepted) => {
                assert_eq!(expected, "refused");
            }
            MessageApplied::Answered(reply) => {
                let CentralCallReply::MessageStatusDetail(envelope) = *reply else {
                    panic!("expected a status detail");
                };
                if let Some(detail) = envelope.body.detail {
                    assert_eq!(expected, "delivered");
                    assert!(matches!(
                        detail.status,
                        MessageStatus::Delivered {
                            deadline_passed: false,
                            ..
                        }
                    ));
                    assert_eq!(detail.wait.unwrap().reason, MessageWaitReason::NoWayIn);
                } else {
                    assert_eq!(expected, "absent");
                }
            }
            MessageApplied::Refused(reason) => panic!("unexpected refusal {reason:?}"),
        }
        assert!(!loan.alarm_marked());
        loan.commit().await;
    }
}
