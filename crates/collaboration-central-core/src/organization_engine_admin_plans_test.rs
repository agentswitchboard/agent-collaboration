use super::{corrupt, retained_engine_result};

#[test]
fn engine_repair_receipt_accepts_only_domain_refusals() {
    for reason in [
        "conflict",
        "notFound",
        "notRetired",
        "discardUnsupported",
        "stale",
        "subjectUnreadable",
    ] {
        let encoded = format!(r#"{{"result":"refused","reason":"{reason}"}}"#);
        assert_eq!(
            serde_json::to_string(&retained_engine_result(&encoded).unwrap()).unwrap(),
            encoded
        );
    }
    for reason in [
        "nameInUse",
        "notPermitted",
        "secondFactorRequired",
        "refreshRequired",
        "authorizationSyncRequired",
        "expired",
        "requestTime",
        "requestReused",
        "rejected",
    ] {
        let encoded = format!(r#"{{"result":"refused","reason":"{reason}"}}"#);
        assert_eq!(
            retained_engine_result(&encoded),
            Err(corrupt("runtime_request_log.answer"))
        );
    }
}
