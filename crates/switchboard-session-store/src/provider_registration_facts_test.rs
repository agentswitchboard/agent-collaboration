use super::{
    RegistrationEnrollmentId, RegistrationOrganizationId, StoredSessionKind,
    StoredSessionSettlement,
};

#[test]
fn stored_session_facts_keep_the_original_named_json() {
    let delegate = r#"{"kind":"delegate","parent":"019abcde-f001-7a23-8b45-6789abcdef25"}"#;
    let kind: StoredSessionKind = serde_json::from_str(delegate).unwrap();
    assert_eq!(serde_json::to_string(&kind).unwrap(), delegate);

    for cause in ["endedForGood", "givenUp", "revoked", "machineRevoked"] {
        let json = format!(
            r#"{{"state":"ended","cause":{{"kind":"{cause}"}},"time":"2026-12-03T11:20:00.000Z"}}"#
        );
        let settlement: StoredSessionSettlement = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&settlement).unwrap(), json);
    }
}

#[test]
fn stored_session_facts_reject_wrong_identity_time_and_record_shapes() {
    for id in [
        "019abcde-f001-4a23-8b45-6789abcdef25",
        "019abcde-f001-7a23-7b45-6789abcdef25",
        "019ABCDE-F001-7A23-8B45-6789ABCDEF25",
    ] {
        assert!(id.parse::<RegistrationEnrollmentId>().is_err());
        assert!(id.parse::<RegistrationOrganizationId>().is_err());
        let delegate = format!(r#"{{"kind":"delegate","parent":"{id}"}}"#);
        assert!(serde_json::from_str::<StoredSessionKind>(&delegate).is_err());
    }
    for malformed in [
        r#"["ordinary"]"#,
        r#"{"kind":"ordinary","kind":"ordinary"}"#,
        r#"{"kind":"ordinary","parent":null}"#,
    ] {
        assert!(serde_json::from_str::<StoredSessionKind>(malformed).is_err());
    }
    for malformed in [
        r#"["ended",{"kind":"givenUp"},"2026-12-03T11:20:00.000Z"]"#,
        r#"{"state":"ended","cause":["givenUp"],"time":"2026-12-03T11:20:00.000Z"}"#,
        r#"{"state":"ended","cause":{"kind":"givenUp","extra":true},"time":"2026-12-03T11:20:00.000Z"}"#,
        r#"{"state":"ended","cause":{"kind":"givenUp"},"time":"2026-12-03T11:20:00.000+00:00"}"#,
        r#"{"state":"ended","cause":{"kind":"givenUp"},"time":"2026-12-03T11:20:00Z"}"#,
    ] {
        assert!(serde_json::from_str::<StoredSessionSettlement>(malformed).is_err());
    }
}
