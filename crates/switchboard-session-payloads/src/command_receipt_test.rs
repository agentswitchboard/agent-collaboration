use super::{BodyBlobId, CommandReceiptState, CommandReceiptStatus, CommandRefusalCode, Sha256Hex};

#[test]
fn a_blob_id_must_be_a_canonical_uuid_v7() {
    assert!(
        "019f0000-0000-7000-8000-000000000001"
            .parse::<BodyBlobId>()
            .is_ok()
    );
    for refused in [
        "019F0000-0000-7000-8000-000000000001",
        "019f0000-0000-4000-8000-000000000001",
        "019f0000-0000-7000-c000-000000000001",
        "019f00000000-7000-8000-000000000001-",
        "",
    ] {
        assert!(refused.parse::<BodyBlobId>().is_err(), "{refused:?}");
    }
}

#[test]
fn a_digest_must_be_sixty_four_lower_case_hex_digits() {
    assert!("a".repeat(64).parse::<Sha256Hex>().is_ok());
    assert!("A".repeat(64).parse::<Sha256Hex>().is_err());
    assert!("a".repeat(63).parse::<Sha256Hex>().is_err());
    assert!("g".repeat(64).parse::<Sha256Hex>().is_err());
}

#[test]
fn a_receipt_status_round_trips_and_refuses_unknown_fields() {
    let status = CommandReceiptStatus {
        waiting_reason: None,
        state: CommandReceiptState::Refused,
        turn_id: None,
        refusal: Some(CommandRefusalCode::SteerUnsupported),
    };
    let wire = serde_json::to_string(&status).unwrap();
    assert_eq!(wire, r#"{"state":"refused","refusal":"steerUnsupported"}"#);
    assert_eq!(
        serde_json::from_str::<CommandReceiptStatus>(&wire).unwrap(),
        status
    );
    assert!(
        serde_json::from_str::<CommandReceiptStatus>(r#"{"state":"refused","sender":"x"}"#)
            .is_err()
    );
}
