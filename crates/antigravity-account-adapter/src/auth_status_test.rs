use super::*;
use crate::test_fixtures::id;

#[test]
fn signed_in_lines_yield_the_principal_and_signed_out_lines_yield_none() {
    for (line, expected) in [
        (
            "Signed in as alice@example.com (Google OAuth).\n",
            "alice@example.com",
        ),
        ("Signed in as fixture (Google OAuth)", "fixture"),
        (
            "  Signed in as Bob@Example.com (Google OAuth)  ",
            "Bob@Example.com",
        ),
    ] {
        assert_eq!(
            parse_agy_login_status(line).unwrap().as_deref(),
            Some(expected),
            "{line}"
        );
    }
    for signed_out in [
        "Error: not signed in; run 'agy login' to sign in\n",
        "Error: not signed in",
        "not signed in\n",
        "  Error: not signed in  ",
    ] {
        assert_eq!(parse_agy_login_status(signed_out).unwrap(), None);
    }
}

#[test]
fn crashes_and_unknown_lines_fail_closed() {
    for bad in [
        "",
        "Error: unknown flag",
        "Error: unknown flag: --status",
        "Error: not signed in; unexpected crash",
        "Error: not signed in; run 'agy login' to sign in\npanic: runtime error",
        "Error: not signed in yet",
        "panic: runtime error",
        "Signed in as  (Google OAuth).",
        "Signed in as two words (Google OAuth).",
        "Signed in as fixture (Google OAuth)..",
        "Signed in as fixture (API key)",
        "Signed in as fix\tture (Google OAuth)",
        "signed in as fixture (Google OAuth)",
    ] {
        assert!(
            matches!(
                parse_agy_login_status(bad),
                Err(Error::InvalidProbeOutput { .. })
            ),
            "{bad:?}"
        );
    }
}

fn slot() -> PrincipalSlotId {
    PrincipalSlotId::new_v7(1, [1; 10])
}

#[test]
fn mapping_reports_oauth_api_key_signed_out_and_mismatch() {
    let profile = id(1);
    let AuthProbeResult::Authenticated {
        local_digest,
        auth_mode,
        ..
    } = map_agy_auth_status(Some("Alice@Example.com"), None, profile, None, Some(slot())).unwrap()
    else {
        panic!("oauth authenticates")
    };
    assert_eq!(auth_mode, "google-oauth");
    // Case-insensitive identity: the same account in another case is the same principal.
    assert_eq!(
        map_agy_auth_status(
            Some("alice@example.com"),
            None,
            profile,
            Some(&local_digest),
            Some(slot())
        )
        .unwrap(),
        map_agy_auth_status(Some("Alice@Example.com"), None, profile, None, Some(slot())).unwrap()
    );
    let mismatch = map_agy_auth_status(
        Some("mallory@example.com"),
        None,
        profile,
        Some(&local_digest),
        Some(slot()),
    )
    .unwrap();
    assert!(matches!(
        mismatch,
        AuthProbeResult::PrincipalMismatch { .. }
    ));
    let Ok(AuthProbeResult::Authenticated { auth_mode, .. }) =
        map_agy_auth_status(None, Some("gemini-api-key"), profile, None, Some(slot()))
    else {
        panic!("a sealed key authenticates")
    };
    assert_eq!(auth_mode, "gemini-api-key");
    assert_eq!(
        map_agy_auth_status(None, None, profile, None, Some(slot())).unwrap(),
        AuthProbeResult::SignedOut
    );
    assert_eq!(
        map_agy_auth_status(Some("alice@example.com"), None, profile, None, None).unwrap(),
        AuthProbeResult::Unavailable
    );
}
