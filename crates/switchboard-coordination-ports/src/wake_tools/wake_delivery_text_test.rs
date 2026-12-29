use super::{WakeDeliveryState, delivery_text};
use workspace_model::s4a_wake_wire::WakeDeliveryFailureReason;
#[test]
fn a_delivery_names_the_known_cause_only_when_definitively_undelivered() {
    let closed = Some(WakeDeliveryFailureReason::SessionClosed);
    assert_eq!(
        delivery_text(WakeDeliveryState::NotDelivered, closed),
        "not delivered (session closed)"
    );
    assert_eq!(
        delivery_text(WakeDeliveryState::NotDelivered, None),
        "not delivered"
    );
    assert_eq!(
        delivery_text(WakeDeliveryState::Accepted, closed),
        "accepted by the session"
    );
}

#[test]
fn failure_reason_survives_all_delivery_renderings() {
    use super::answer_text;
    use serde_json::json;
    let id = "019f0000-0000-7000-8000-000000000005";
    let at = "2030-01-01T00:00:00Z";
    let delivery = json!({"deliveryId":id,"wakeId":id,"occurrenceId":id,"coveredThroughAt":at,
"state":"notDelivered","failureReason":"machineNotConnected"});
    let wake = json!({
    "wakeId":id,"creator":{"kind":"owner","personId":id},
    "target":{"machineId":id,"sessionId":"session"},"deliveryMode":"auto",
    "generationGuard":null,"timing":{"kind":"interval","seconds":900},
    "createdAt":at,"expiresAt":"2030-01-02T00:00:00Z","state":{"state":"active"},
    "nextDueAt":"2030-01-01T00:15:00Z","firstFire":null,"latestDelivery":delivery,"latestChangeId":id
    });
    for answer in [
        json!({"kind":"shown","wake":wake,"text":"saved text"}),
        json!({"kind":"deliveryShown","delivery":delivery}),
        json!({"kind":"deliveriesListed","wakeId":id,"limit":1,"afterDeliveryId":null,"deliveries":[delivery],"nextAfterDeliveryId":null}),
        json!({"kind":"deliveryReconciled","deliveryId":id,"operationId":id,"evidence":{"kind":"notDelivered"},"state":"notDelivered","failureReason":"machineNotConnected"}),
    ] {
        let expected = if answer.get("kind").and_then(serde_json::Value::as_str)
            == Some("deliveryReconciled")
        {
            "it ended without reaching the session (machine not connected)"
        } else {
            "not delivered (machine not connected)"
        };
        let rendered = answer_text(&serde_json::from_value(answer).unwrap());
        assert!(rendered.contains(expected), "{rendered}");
    }
}
