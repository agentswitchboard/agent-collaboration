use super::*;

#[test]
fn snapshot_limits_for_person_fleet_stay_at_five_minutes() {
    let policy = PersonRequestPolicy {
        issuer: "issuer".into(),
        audience: "admin".into(),
        public_origin: "https://central.example.invalid".into(),
    };
    let mut claims: PersonClaims = serde_json::from_value(serde_json::json!({
        "iss":"issuer", "aud":"admin", "token_profile":"person-fleet",
        "sub":"019f0000-0000-7000-8000-00000000e002", "sid":"019f0000-0000-7000-8000-00000000e003",
        "organization_id":"019f0000-0000-7000-8000-00000000e001",
        "authorization_subject_id":"019f0000-0000-7000-8000-00000000e005",
        "person_revision":1,"organization_revision":1,"permission_policy_digest":"policy",
        "permissions":[],"iat":100,"exp":400,"cnf":{"jkt":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
        "session_expires_at_ms":7200000,"authorization_snapshot_at_ms":100000,
        "authorization_snapshot_valid_until_ms":400000
    })).unwrap();
    assert_eq!(validate_person(&claims, &policy, 100_000), Ok(400_000));
    for minutes in [6, 60] {
        claims.authorization_snapshot_valid_until_ms.0 = 100_000 + minutes * 60_000;
        assert_eq!(
            validate_person(&claims, &policy, 100_000),
            Err(PersonRequestRefusal::ExpiryBounds)
        );
    }
}
