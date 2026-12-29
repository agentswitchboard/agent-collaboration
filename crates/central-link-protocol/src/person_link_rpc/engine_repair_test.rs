use super::{
    EngineRepairFailureClass, OrganizationEngineRepairReply as Reply,
    OrganizationEngineRepairRequest as Request,
};
use serde_json::{from_value, json, to_value};

const ATTEMPT: &str = "019f0000-0000-7000-8000-00000000d201";
const OPERATION: &str = "019f0000-0000-7000-8000-00000000d202";

#[test]
fn engine_repair_requests_are_closed_and_only_mutations_require_operation_ids() {
    for (mut body, read) in [
        (json!({"operation":"health"}), true),
        (json!({"operation":"listRetired","limit":1}), true),
        (
            json!({"operation":"listRetired","after":ATTEMPT,"limit":100}),
            true,
        ),
        (
            json!({"operation":"retry","attemptId":ATTEMPT,"operationId":OPERATION}),
            false,
        ),
        (
            json!({"operation":"discard","attemptId":ATTEMPT,"operationId":OPERATION}),
            false,
        ),
    ] {
        let request: Request = from_value(body.clone()).unwrap();
        assert_eq!(request.is_read(), read);
        assert_eq!(to_value(request).unwrap(), body);
        body["extra"] = json!(1);
        assert!(from_value::<Request>(body).is_err());
    }
    for body in [
        json!({"operation":"listRetired","limit":0}),
        json!({"operation":"listRetired","limit":101}),
        json!({"operation":"retry","attemptId":ATTEMPT}),
        json!({"operation":"discard","operationId":"invalid","attemptId":ATTEMPT}),
    ] {
        assert!(from_value::<Request>(body).is_err());
    }
}

#[test]
fn engine_repair_replies_preserve_milliseconds_and_only_known_failure_classes() {
    for class in [
        "corruptRow",
        "constraintViolated",
        "statementRejected",
        "refused",
        "otherStoreUnavailable",
    ] {
        let body = json!({"result":"health","kinds":[{
            "kind":"wakeTimer","failing":1,"retired":0,"oldestFirstFailedAtMillis":1797890100123_i64,
            "lastFailure":class
        }],"alarmAtMillis":1797890100456_i64,"alarmMissing":false});
        let reply: Reply = from_value(body.clone()).unwrap();
        assert_eq!(to_value(reply).unwrap(), body);
    }
    assert!(from_value::<EngineRepairFailureClass>(json!("unknown")).is_err());
    assert!(from_value::<Reply>(json!({"result":"retried","extra":true})).is_err());
    assert!(
        from_value::<Reply>(json!({"result":"refused","reason":{"kind":"requestReused"}})).is_err()
    );
}

#[test]
fn retired_deliveries_are_distinct_from_attempt_counts() {
    for kind in ["s4aWake", "s4aWakeDelivery"] {
        let body = json!({"result":"health","kinds":[{"kind":kind,"failing":0,"retired":0,"oldestFirstFailedAtMillis":null,"lastFailure":null}],"alarmAtMillis":null,"alarmMissing":false,"hasRetiredWakeDeliveries":true});
        let reply: Reply = from_value(body.clone()).unwrap();
        assert_eq!(to_value(reply).unwrap(), body);
    }
}
