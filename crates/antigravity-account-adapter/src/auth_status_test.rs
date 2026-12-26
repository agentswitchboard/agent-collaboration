use super::*;
use crate::test_fixtures::{api_key_profile, oauth_profile};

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
        "Error: not signed in (saved credentials are expired or revoked); run 'agy login' to sign in",
        "Error: not signed in (unrecognized saved credential format); run 'agy login' to sign in",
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
        "Error: could not verify saved credentials: HTTP 502",
        "Error: not signed in (bad (nested)); run 'agy login' to sign in",
        "Error: not signed in (bad\nreason); run 'agy login' to sign in",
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

#[test]
fn mapping_compares_the_enrolled_digest_and_requires_a_slot() {
    let mut profile = oauth_profile(1, 1);
    let first = map_agy_auth_status(Some("Alice@Example.com"), &profile).unwrap();
    let AuthProbeResult::Authenticated {
        ref local_digest,
        ref auth_mode,
        ..
    } = first
    else {
        panic!("oauth authenticates")
    };
    assert_eq!(auth_mode, "google-oauth");
    profile.local_principal_digest = Some(local_digest.clone());
    assert_eq!(
        map_agy_auth_status(Some("alice@example.com"), &profile).unwrap(),
        first
    );
    assert!(matches!(
        map_agy_auth_status(Some("different"), &profile).unwrap(),
        AuthProbeResult::PrincipalMismatch { .. }
    ));
    assert_eq!(
        map_agy_auth_status(None, &profile).unwrap(),
        AuthProbeResult::SignedOut
    );
    profile.principal_slot_id = None;
    assert_eq!(
        map_agy_auth_status(Some("alice@example.com"), &profile).unwrap(),
        AuthProbeResult::Unavailable
    );
}

#[test]
fn an_api_key_profile_cannot_adopt_an_oauth_identity() {
    let profile = api_key_profile(2);
    assert!(matches!(
        map_agy_auth_status(Some("oauth-user"), &profile),
        Err(Error::AuthMethodMismatch)
    ));
    assert!(matches!(
        map_agy_auth_status(None, &profile),
        Ok(AuthProbeResult::Authenticated { auth_mode, .. }) if auth_mode == "gemini-api-key"
    ));
}
