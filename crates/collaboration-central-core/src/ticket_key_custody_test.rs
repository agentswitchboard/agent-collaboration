use super::{CentralRevocationEvent, TicketKeyLifecycle};
use central_storage::{CorruptReason, StoreFailure};

#[test]
fn stored_lifecycle_and_revocation_event_decode_explicitly_refuse_unknown_values() {
    for (raw, expected) in [
        ("staged", TicketKeyLifecycle::Staged),
        ("active", TicketKeyLifecycle::Active),
        ("grace", TicketKeyLifecycle::Grace),
        ("retired", TicketKeyLifecycle::Retired),
        ("revoked", TicketKeyLifecycle::Revoked),
    ] {
        assert_eq!(TicketKeyLifecycle::parse_stored(raw), Ok(expected));
        assert_eq!(expected.as_str(), raw);
    }
    assert_eq!(
        TicketKeyLifecycle::parse_stored("pending"),
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "lifecycle".to_owned(),
            },
        })
    );
    assert_eq!(
        TicketKeyLifecycle::parse_stored("ACTIVE"),
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "lifecycle".to_owned(),
            },
        })
    );

    let staged = CentralRevocationEvent::TicketKeyStaged {
        kid: "0195c1e0-0000-7000-8000-000000000020".to_owned(),
        public_key_b64url: "AAAA".to_owned(),
    };
    let json = serde_json::to_string(&staged).expect("serialize");
    assert_eq!(
        CentralRevocationEvent::decode_stored(staged.event_kind(), &json),
        Ok(staged)
    );

    // Unknown stored event_kind is explicitly refused, never coerced.
    assert_eq!(
        CentralRevocationEvent::decode_stored(
            "member_revoked_future_v99",
            r#"{"kind":"member_revoked_future_v99"}"#
        ),
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::UnknownKind {
                column: "event_kind".to_owned(),
            },
        })
    );

    // Mismatched column kind vs JSON kind is explicitly refused.
    let mismatch = CentralRevocationEvent::decode_stored(
        "ticket_key_revoked",
        r#"{"kind":"ticket_key_retired","kid":"0195c1e0-0000-7000-8000-000000000020"}"#,
    );
    assert_eq!(
        mismatch,
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "event_kind".to_owned(),
            },
        })
    );
}
