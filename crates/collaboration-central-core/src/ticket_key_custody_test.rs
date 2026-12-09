use super::{CentralRevocationEvent, TicketKeyLifecycle};
use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use central_storage::{CorruptReason, StoreFailure};
use fleet_runtime_ports::ML_DSA_65_PUBLIC_KEY_BYTES;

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

    let valid_kid = "0195c1e0-0000-7000-8000-000000000020".to_owned();
    let valid_pk_bytes = vec![0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES];
    let valid_pk_b64url = URL_SAFE_NO_PAD.encode(&valid_pk_bytes);

    for event in [
        CentralRevocationEvent::TicketKeyStaged {
            kid: valid_kid.clone(),
            public_key_b64url: valid_pk_b64url.clone(),
        },
        CentralRevocationEvent::TicketKeyActivated {
            kid: valid_kid.clone(),
        },
        CentralRevocationEvent::TicketKeyGraced {
            kid: valid_kid.clone(),
        },
        CentralRevocationEvent::TicketKeyRetired {
            kid: valid_kid.clone(),
        },
        CentralRevocationEvent::TicketKeyRevoked {
            kid: valid_kid.clone(),
        },
    ] {
        let json = serde_json::to_string(&event).expect("serialize");
        assert_eq!(
            CentralRevocationEvent::decode_stored(event.event_kind(), &json),
            Ok(event)
        );
    }

    let bad_payload = Err(StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "payload_json".to_owned(),
        },
    });

    // Reject invalid public_key_b64url values on TicketKeyStaged:
    // 3-byte key, padded base64url, non-canonical trailing bits, 1951-byte, 1953-byte.
    let padded_pk = URL_SAFE.encode(&valid_pk_bytes);
    assert!(padded_pk.contains('='));
    let mut non_canonical_pk = valid_pk_b64url.clone();
    // 1952 % 3 == 2 -> last base64url char has 2 unused low bits; flipping bit 0 makes it non-canonical.
    let last = non_canonical_pk.pop().expect("non-empty base64url");
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let idx = alphabet
        .iter()
        .position(|&c| c == last as u8)
        .expect("base64url char");
    non_canonical_pk.push(alphabet[idx ^ 1] as char);
    assert_eq!(
        URL_SAFE_NO_PAD.decode(&non_canonical_pk).ok().as_deref(),
        Some(valid_pk_bytes.as_slice())
    );
    assert_ne!(non_canonical_pk, valid_pk_b64url);

    for bad_pk in [
        "AAAA".to_owned(),
        padded_pk,
        non_canonical_pk,
        URL_SAFE_NO_PAD.encode(vec![0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES - 1]),
        URL_SAFE_NO_PAD.encode(vec![0xA5_u8; ML_DSA_65_PUBLIC_KEY_BYTES + 1]),
    ] {
        let ev = CentralRevocationEvent::TicketKeyStaged {
            kid: valid_kid.clone(),
            public_key_b64url: bad_pk,
        };
        let json = serde_json::to_string(&ev).expect("serialize");
        assert_eq!(
            CentralRevocationEvent::decode_stored(ev.event_kind(), &json),
            bad_payload
        );
    }

    // Reject malformed / non-UUIDv7 / uppercase kids across variants.
    for bad_kid in [
        "0195c1e0-0000-4000-8000-000000000020", // UUIDv4
        "0195C1E0-0000-7000-8000-000000000020", // uppercase UUIDv7
        "not-a-uuid",                           // non-UUID
    ] {
        for ev in [
            CentralRevocationEvent::TicketKeyStaged {
                kid: bad_kid.to_owned(),
                public_key_b64url: valid_pk_b64url.clone(),
            },
            CentralRevocationEvent::TicketKeyActivated {
                kid: bad_kid.to_owned(),
            },
            CentralRevocationEvent::TicketKeyRevoked {
                kid: bad_kid.to_owned(),
            },
        ] {
            let json = serde_json::to_string(&ev).expect("serialize");
            assert_eq!(
                CentralRevocationEvent::decode_stored(ev.event_kind(), &json),
                bad_payload
            );
        }
    }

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
