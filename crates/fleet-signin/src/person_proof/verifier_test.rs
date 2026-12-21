use super::{PersonClaims, PersonRequestPolicy, PersonRequestRefusal, validate_person};
use serde_json::json;

#[test]
fn admin_token_refuses_legacy_policy_digest() {
    let policy = PersonRequestPolicy {
        issuer: "https://signin.example".into(),
        audience: "central-admin".into(),
        public_origin: "https://central.example".into(),
    };
    let mut person: PersonClaims = serde_json::from_value(json!({
        "iss":policy.issuer, "aud":policy.audience, "token_profile":"person-fleet",
        "sub":"019f0000-0000-7000-8000-00000000d202", "sid":"019f0000-0000-7000-8000-00000000d206",
        "organization_id":"019f0000-0000-7000-8000-00000000d201",
        "authorization_subject_id":"019f0000-0000-7000-8000-00000000d203",
        "iat":1_900_000_000, "exp":1_900_000_290, "cnf":{"jkt":"A".repeat(43)},
        "person_revision":4, "organization_revision":3, "permissions":["organization:view"],
        "permission_policy_digest":"cae0eb3716ec9729e3f61674ef53306e0ac7119f626d93e01ec205fd79d30d7bd1dcede94530a6b1c094d6d2dacfd1089a99941ac76db009911a24011ad2bf4d",
        "session_expires_at_ms":1_900_086_400_000_i64,
        "authorization_snapshot_at_ms":1_900_000_000_000_i64,
        "authorization_snapshot_valid_until_ms":1_900_000_200_000_i64
    })).unwrap();
    let now_ms = 1_900_000_000_000;
    assert!(validate_person(&person, &policy, now_ms).is_ok());
    person.permission_policy_digest = "a".repeat(64);
    assert_eq!(
        validate_person(&person, &policy, now_ms),
        Err(PersonRequestRefusal::PersonClaims)
    );
}
