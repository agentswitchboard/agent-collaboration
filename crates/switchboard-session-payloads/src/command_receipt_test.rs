use super::{
    BodyBlobId, CommandReceiptState, CommandReceiptStatus, CommandRefusalCode, CommandTextError,
    LargeBodyRef, Sha512Hex,
};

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
fn a_digest_must_be_128_lower_case_hex_digits() {
    assert!("0123456789abcdef".repeat(8).parse::<Sha512Hex>().is_ok());
    for refused in [
        "a".repeat(64),
        "a".repeat(127),
        "a".repeat(129),
        "A".repeat(128),
        "g".repeat(128),
    ] {
        assert_eq!(
            refused.parse::<Sha512Hex>(),
            Err(CommandTextError::NotSha512Hex)
        );
    }
}

#[test]
fn large_body_reference_requires_the_full_sha512_wire_field() {
    let mut wire = serde_json::json!({
        "blobId": "019f0000-0000-7000-8000-000000000001",
        "mediaType": "text/plain",
        "name": "body",
        "fullBytes": "3",
        "sha512Hex": "b".repeat(128),
        "partOrder": 0,
    });
    let reference: LargeBodyRef = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(reference).unwrap(), wire);
    wire["sha512Hex"] = "b".repeat(64).into();
    assert!(serde_json::from_value::<LargeBodyRef>(wire.clone()).is_err());
    wire.as_object_mut().unwrap().remove("sha512Hex");
    wire["sha256Hex"] = "b".repeat(64).into();
    assert!(serde_json::from_value::<LargeBodyRef>(wire).is_err());
}

#[test]
fn a_receipt_status_round_trips_and_refuses_unknown_fields() {
    let status = CommandReceiptStatus {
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
