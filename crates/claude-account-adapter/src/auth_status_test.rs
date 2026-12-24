use super::*;
use crate::test_fixtures::id;

const SIGNED_OUT_2_1_356: &str = r#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty","analyticsDisabled":false,"projectsDirectory":"/fixture/config/projects","configDirectory":"/fixture/config","loginExpiresAt":null,"consoleProfileSignInOffered":true}"#;

fn signed_in(extra: &str) -> Vec<u8> {
    format!(
        r#"{{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"/fixture/config"{extra}}}"#
    )
    .into_bytes()
}

fn slot() -> PrincipalSlotId {
    PrincipalSlotId::from_uuid(id(4).as_uuid()).unwrap()
}

#[test]
fn parses_the_recorded_signed_out_probe() {
    let status = parse_claude_auth_status_json(SIGNED_OUT_2_1_356.as_bytes()).unwrap();
    assert!(!status.logged_in);
    assert_eq!(status.auth_method, "none");
    assert_eq!(status.api_provider, "firstParty");
    assert_eq!(status.login_expires_at_ms, None);
    status
        .check_config_directory(Path::new("/fixture/config"))
        .unwrap();
    assert!(matches!(
        status.check_config_directory(Path::new("/elsewhere")),
        Err(Error::ConfigDirectoryMismatch)
    ));
    assert_eq!(
        map_auth_status(&status, None, Some(slot()), 0).unwrap(),
        AuthProbeResult::SignedOut
    );
}

#[test]
fn refuses_malformed_or_contradictory_status() {
    for bad in [
        &b"not json"[..],
        br#"[]"#,
        br#"{"authMethod":"none","apiProvider":"firstParty"}"#,
        br#"{"loggedIn":"no","authMethod":"none","apiProvider":"firstParty"}"#,
        br#"{"loggedIn":true,"authMethod":"none","apiProvider":"firstParty"}"#,
        br#"{"loggedIn":false,"authMethod":"claude.ai","apiProvider":"firstParty"}"#,
        br#"{"loggedIn":false,"authMethod":"","apiProvider":"firstParty"}"#,
        br#"{"loggedIn":false,"authMethod":"none","apiProvider":" "}"#,
        br#"{"loggedIn":false,"authMethod":"none","apiProvider":"x","loginExpiresAt":true}"#,
        br#"{"loggedIn":false,"authMethod":"none","apiProvider":"x","loginExpiresAt":"soon"}"#,
        br#"{"loggedIn":false,"authMethod":"none","apiProvider":"x","loginExpiresAt":-5}"#,
        br#"{"loggedIn":false,"authMethod":"none","apiProvider":"x","email":"a\u0000b"}"#,
    ] {
        assert!(
            matches!(
                parse_claude_auth_status_json(bad),
                Err(Error::MalformedAuthStatus { .. })
            ),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn maps_identity_expiry_and_mismatch() {
    let status = parse_claude_auth_status_json(&signed_in(
        r#","email":"Owner@Example.test","orgId":"org-1","subscriptionType":"max","loginExpiresAt":"2030-01-01T00:00:10Z""#,
    ))
    .unwrap();
    let expires = status.login_expires_at_ms.unwrap();
    let AuthProbeResult::Authenticated {
        local_digest,
        principal_slot_id,
        auth_mode,
        plan_type,
    } = map_auth_status(&status, None, Some(slot()), expires - 1).unwrap()
    else {
        panic!("authenticated")
    };
    assert_eq!(principal_slot_id, slot());
    assert_eq!(auth_mode, "claude.ai");
    assert_eq!(plan_type.as_deref(), Some("max"));
    assert!(matches!(
        map_auth_status(&status, None, Some(slot()), expires).unwrap(),
        AuthProbeResult::ReauthRequired { .. }
    ));
    let other =
        LocalPrincipalDigest::try_from("claude:org-1:someone@example.test".to_owned()).unwrap();
    assert!(matches!(
        map_auth_status(&status, Some(&other), Some(slot()), 0).unwrap(),
        AuthProbeResult::PrincipalMismatch { .. }
    ));
    assert_eq!(
        map_auth_status(&status, Some(&local_digest), Some(slot()), 0).unwrap(),
        map_auth_status(&status, None, Some(slot()), 0).unwrap()
    );
    assert_eq!(
        map_auth_status(&status, None, None, 0).unwrap(),
        AuthProbeResult::Unavailable
    );
    let numeric =
        parse_claude_auth_status_json(&signed_in(r#","loginExpiresAt":1893456000000"#)).unwrap();
    assert_eq!(numeric.login_expires_at_ms, Some(1_893_456_000_000));
}
