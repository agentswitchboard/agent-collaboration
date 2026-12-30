use super::*;
use crate::{BucketQuotaHealth, LocalPrincipalDigest, QuotaWindow};

#[test]
fn account_endpoints_round_trip_only_canonical_ids() {
    use AccountHarnessKind as Kind;
    for (endpoint, kind) in [
        ("codex-local", Kind::Codex),
        ("claude-local", Kind::Claude),
        ("antigravity-local", Kind::Antigravity),
        ("grok-local", Kind::GrokBuild),
        ("cursor-local", Kind::Cursor),
    ] {
        assert_eq!(kind.canonical_endpoint_id(), endpoint);
        assert_eq!(Kind::from_canonical_endpoint_id(endpoint), Some(kind));
    }
    for unknown in ["", "other-local", "Grok-local", "cursor-local ", "codex"] {
        assert_eq!(Kind::from_canonical_endpoint_id(unknown), None);
    }
}

#[test]
fn auth_methods_have_explicit_tags() {
    for (method, tag) in [
        (HarnessAuthMethod::OAuth, "oauth"),
        (HarnessAuthMethod::SetupToken, "setupToken"),
        (HarnessAuthMethod::ApiKey, "apiKey"),
    ] {
        assert_eq!(serde_json::to_value(method).unwrap(), tag);
    }
}

#[test]
fn identifiers_check_version_variant_and_canonical_decoding() {
    let id = AccountProfileId::new_v7(123, [0xab; 10]);
    assert_eq!(AccountProfileId::from_uuid(id.as_uuid()), Ok(id));
    assert_eq!(AccountProfileId::try_from(String::from(id)), Ok(id));
    assert!(AccountProfileId::try_from(id.as_uuid().simple().to_string()).is_err());
    let uppercase = id.as_uuid().hyphenated().to_string().to_uppercase();
    assert_ne!(uppercase, String::from(id));
    assert_eq!(AccountProfileId::try_from(uppercase), Err(InvalidUuidV7));
    assert!(PrincipalSlotId::from_uuid(Uuid::nil()).is_err());
    assert!(CeremonyId::from_uuid(Uuid::from_u128(7 << 76)).is_err());
    assert!(ReservationId::from_uuid(Uuid::from_u128(1 << 63)).is_err());
    assert_eq!(DoorEpoch(u64::MAX).next(), None);
}

#[test]
fn labels_are_bounded_and_local_fingerprints_stay_redacted() {
    for bad in [" ".to_owned(), "bad\n".to_owned(), "a".repeat(129)] {
        assert!(ProfileLabel::try_from(bad).is_err());
    }
    assert_eq!(
        ProfileLabel::try_from(" work ".to_owned())
            .unwrap()
            .as_str(),
        "work"
    );
    assert!(LocalPrincipalDigest::try_from(" ".to_owned()).is_err());
    let digest = LocalPrincipalDigest::try_from("fixture".to_owned()).unwrap();
    assert!(!format!("{digest:?}").contains("fixture"));
}

#[test]
fn quota_constructor_boundaries() {
    for used in 0..=u8::MAX {
        assert_eq!(
            QuotaWindow::from_minutes(300, used, None).is_ok(),
            used <= 100
        );
        for (usage, remaining) in [(Some(used), None), (None, Some(used))] {
            assert_eq!(
                BucketQuotaHealth::new("limit".into(), usage, remaining, None).is_ok(),
                used <= 100
            );
        }
    }
}

#[test]
fn duration_and_basis_point_boundaries() {
    use crate::{QuotaWindowKind as K, WeeklyQuotaFloorBps};
    for (minutes, kind) in [
        (1440, K::Short),
        (1441, K::Rolling),
        (10079, K::Rolling),
        (10080, K::Weekly),
    ] {
        assert_eq!(K::from_minutes(minutes), kind);
        assert!(QuotaWindow::new(minutes, kind, 0, 10_001, None).is_err());
    }
    assert!(QuotaWindow::from_minutes(0, 0, None).is_err());
    for value in 0..=u16::MAX {
        assert_eq!(WeeklyQuotaFloorBps::try_from(value).is_ok(), value <= 10000);
    }
}

#[test]
fn canonical_endpoint_ids_name_exactly_their_harness() {
    for (endpoint, harness) in [
        ("codex-local", Some(AccountHarnessKind::Codex)),
        ("claude-local", Some(AccountHarnessKind::Claude)),
        ("antigravity-local", Some(AccountHarnessKind::Antigravity)),
        ("cursor-local", Some(AccountHarnessKind::Cursor)),
        ("Claude-local", None),
        ("claude-local ", None),
        ("grok-build-local", None),
        ("", None),
    ] {
        assert_eq!(
            AccountHarnessKind::from_canonical_endpoint_id(endpoint),
            harness,
            "{endpoint:?}"
        );
    }
}
