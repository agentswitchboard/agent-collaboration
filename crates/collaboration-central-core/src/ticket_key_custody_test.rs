use super::TicketKeyLifecycle;
use central_storage::{CorruptReason, StoreFailure};

/// Stored revocation events are decoded and tested with their owner,
/// `fleet_signin::revocation_log`.
#[test]
fn stored_lifecycle_decode_explicitly_refuses_unknown_values() {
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
    for raw in ["pending", "ACTIVE"] {
        assert_eq!(
            TicketKeyLifecycle::parse_stored(raw),
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "lifecycle".to_owned(),
                },
            })
        );
    }
}
