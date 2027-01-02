#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use serde_json::{Value, json};

pub(super) fn valid_wake_outputs() -> impl Iterator<Item = (&'static str, Value)> {
    let wake = "019a0000-0000-7000-8000-000000000001";
    let operation = "019a0000-0000-7000-8000-000000000002";
    let delivery_id = "019a0000-0000-7000-8000-000000000003";
    let occurrence = "019a0000-0000-7000-8000-000000000004";
    let due = "2026-11-23T02:00:00Z";
    let expires = "2026-11-24T02:00:00Z";
    let target = json!({"machineId":"019a0000-0000-7000-8000-000000000005","sessionId":"fixture"});
    let timing = json!({"kind":"at","at":due});
    let delivery = json!({
        "deliveryId":delivery_id,"wakeId":wake,"occurrenceId":occurrence,
        "coveredThroughAt":due,"state":"accepted"
    });
    [
        ("wake_send", json!({"kind":"created","wakeId":wake,"operationId":operation,
            "deliveryMode":"auto","timing":timing,"nextDueAt":due,"expiresAt":expires,
            "replacedWakeId":null})),
        ("wake_list", json!({"kind":"listed","limit":50,"afterWakeId":null,
            "wakes":[],"nextAfterWakeId":null})),
        ("wake_show", json!({"kind":"shown","text":"check the job","wake":{
            "wakeId":wake,"creator":{"kind":"session","session":target},"target":target,
            "deliveryMode":"auto","generationGuard":null,"timing":timing,"createdAt":due,
            "expiresAt":expires,"state":{"state":"active"},"nextDueAt":due,
            "firstFire":null,"latestDelivery":null,"latestChangeId":operation
        }})),
        ("wake_cancel", json!({"kind":"cancelled","operationId":operation,
            "wakeId":wake,"deliveryOutcome":"noDelivery"})),
        ("wake_pause", json!({"kind":"paused","operationId":operation,"wakeId":wake})),
        ("wake_resume", json!({"kind":"resumed","operationId":operation,"wakeId":wake,"nextDueAt":due})),
        ("wake_delivery_list", json!({"kind":"deliveriesListed","wakeId":wake,"limit":50,
            "afterDeliveryId":null,"deliveries":[delivery],"nextAfterDeliveryId":null})),
        ("wake_delivery_show", json!({"kind":"deliveryShown","delivery":delivery})),
        ("wake_delivery_reconcile", json!({"kind":"deliveryReconciled","operationId":operation,
            "deliveryId":delivery_id,"evidence":{"kind":"acceptedBySession","acceptedAt":due},"state":"accepted"})),
        ("wake_delivery_discard", json!({"kind":"deliveryDiscarded","operationId":operation,
            "deliveryId":delivery_id,"possiblyDelivered":true})),
        ("wake_retry_delivery", json!({"kind":"deliveryRetryScheduled","operationId":operation,"deliveryId":delivery_id})),
        ("wake_discard_delivery", json!({"kind":"retiredDeliveryDiscarded","operationId":operation,"deliveryId":delivery_id})),
        ("wake_operation_show", json!({"kind":"operationShown","operationId":operation,"status":{"status":"notFound"}})),
        ("wake_wait_first_fire", json!({"kind":"fired","occurrenceId":occurrence,"dueAt":due,"firedAt":due})),
    ].into_iter().map(|(tool, value)| (tool, json!({"kind":"returned","value":value})))
}
