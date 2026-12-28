use super::*;
use crate::RefreshUncertainty;
use serde_json::json;

#[test]
fn ready_item_round_trips_its_cached_access_and_an_item_without_one_asks_for_login() {
    let ready = StoredFleetCredential::Ready {
        private_key: Zeroizing::new("fixture-key".to_owned()),
        refresh_token: Zeroizing::new("fixture-refresh".to_owned()),
        access: CachedFleetAccess {
            token: Zeroizing::new("fixture.access.token".to_owned()),
            expires_at_seconds: 1_900_000_300,
        },
    };
    let encoded = encode_item(&ready).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&encoded).unwrap(),
        json!({
            "state":"ready", "private_key":"fixture-key", "refresh_token":"fixture-refresh",
            "access":{"token":"fixture.access.token", "expires_at_seconds":1_900_000_300},
        })
    );
    let Ok(StoredFleetCredential::Ready {
        private_key,
        refresh_token,
        access,
    }) = decode_item(&encoded)
    else {
        panic!("a saved ready item must decode as ready");
    };
    assert_eq!(
        (private_key.as_str(), refresh_token.as_str()),
        ("fixture-key", "fixture-refresh")
    );
    assert_eq!(access.token.as_str(), "fixture.access.token");
    assert_eq!(access.expires_at_seconds, 1_900_000_300);

    // The item v0.1.208 wrote: no cached access.
    let older =
        json!({"state":"ready", "private_key":"fixture-key", "refresh_token":"fixture-refresh"});
    let refused = decode_item(&serde_json::to_vec(&older).unwrap()).err();
    assert_eq!(refused, Some(FleetCredentialError::InvalidStoredCredential));
    let message = FleetCredentialError::InvalidStoredCredential.to_string();
    assert!(message.contains("codex-router central login [--target <file>]"));
    assert!(!message.contains("fixture"));
}

#[test]
fn login_recovery_names_the_optional_target_and_the_session_workspace_command() {
    for (error, expected_login) in [
        (
            FleetCredentialError::Missing,
            "Central login missing from the Keychain. Run codex-router central login [--target <file>]",
        ),
        (
            FleetCredentialError::InvalidStoredCredential,
            "the saved Central login cannot be read. Run codex-router central login [--target <file>] again",
        ),
        (
            FleetCredentialError::SignInAgain(RefreshUncertainty::NoSavedSuccessor),
            "the saved Central credential may have been spent (a prior refresh has no saved successor). Run codex-router central login [--target <file>] again",
        ),
    ] {
        assert_eq!(
            error.to_string(),
            format!(
                "{expected_login} (for chat admission or listing this Mac's allowed workspaces without person login, run codex-router session default-workspace show --json)."
            ),
        );
    }
}

#[test]
fn decoding_refuses_an_empty_refresh_token_and_keeps_the_login_required_marker() {
    let empty_refresh = json!({
        "state":"ready", "private_key":"fixture-key", "refresh_token":"",
        "access":{"token":"fixture.access.token", "expires_at_seconds":1},
    });
    assert_eq!(
        decode_item(&serde_json::to_vec(&empty_refresh).unwrap()).err(),
        Some(FleetCredentialError::InvalidStoredCredential)
    );
    let marker =
        json!({"state":"loginRequired", "refresh_attempt":"019f0000-0000-7000-8000-00000000b201"});
    assert!(matches!(
        decode_item(&serde_json::to_vec(&marker).unwrap()),
        Ok(StoredFleetCredential::LoginRequired { .. })
    ));
}

#[test]
fn cli_mint_response_requires_exact_fields_and_a_credential_free_wss_url() {
    let target = FleetTarget::from_json(
        br#"{
        "issuer":"https://signin.example.invalid",
        "organizationId":"019f0000-0000-7000-8000-00000000b201",
        "centralAdminAudience":"https://central.example.invalid/admin",
        "centralPublicOrigin":"https://central.example.invalid",
        "ownerFleetCliClientId":"owner"
    }"#,
    )
    .unwrap();
    let path = format!(
        "/v1/organizations/{}/ws/cli",
        target.organization().as_str()
    );
    let expected = format!("wss://central.example.invalid{path}");
    let valid = json!({"token":"abc.def.xyz", "url":expected});
    let decode = |body: serde_json::Value| {
        CliWsUpgrade::decode(&serde_json::to_vec(&body).unwrap(), &target)
    };
    let upgrade = decode(valid).unwrap();
    assert_eq!(upgrade.url.as_str(), expected);
    assert_eq!(upgrade.token.as_str(), "abc.def.xyz");
    assert!(
        decode(
            json!({"token":"abc.def.xyz", "url":format!("wss://central.example.invalid:443{path}")})
        )
        .is_ok()
    );

    for url in [
        format!("ws://127.0.0.1{path}"),
        format!("wss://@central.example.invalid{path}"),
        format!("wss://user:password@central.example.invalid{path}"),
        format!("{expected}?extra=1"),
        format!("{expected}#fragment"),
        format!("wss://central.example.invalid/alternate/..{path}"),
        format!("wss://different.example.invalid{path}"),
        format!("wss://central.example.invalid:8443{path}"),
        format!("wss://central.example.invalid?ignored{path}"),
        format!("wss://central.example.invalid#ignored{path}"),
        "wss://central.example.invalid/v1/organizations/019f0000-0000-7000-8000-00000000b202/ws/cli".to_owned(),
    ] {
        assert!(matches!(decode(json!({"token":"abc.def.xyz", "url":url})), Err(PersonLinkError::InvalidMintResponse)), "{url}");
    }
    for token in [
        "",
        "abc,def",
        "abc def",
        "abc\r\ndef",
        &"a".repeat(16 * 1024 + 1),
    ] {
        assert!(matches!(
            decode(json!({"token":token, "url":expected})),
            Err(PersonLinkError::InvalidMintResponse)
        ));
    }
    assert!(matches!(
        decode(json!({"token":"abc.def.xyz", "url":expected, "extra":true})),
        Err(PersonLinkError::InvalidMintResponse)
    ));
}

#[test]
fn person_token_must_match_target_organization_and_proof_key() {
    let target = FleetTarget::from_json(
        br#"{
        "issuer":"https://signin.example.invalid",
        "organizationId":"019f0000-0000-7000-8000-00000000b201",
        "centralAdminAudience":"https://central.example.invalid/admin",
        "centralPublicOrigin":"https://central.example.invalid",
        "ownerFleetCliClientId":"owner"
    }"#,
    )
    .unwrap();
    let mut claims = json!({
        "aud":"https://central.example.invalid/admin", "client_id":"owner",
        "token_profile":"person-fleet", "cnf":{"jkt":"expected"}, "exp":1900000300,
    });
    let verify = |claims: &serde_json::Value, key| {
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        verify_binding(&format!("header.{encoded}.signature"), &target, key)
    };
    assert_eq!(
        verify(&claims, "expected"),
        Err(TokenExchangeError::Binding)
    );
    claims["organization_id"] = json!("019f0000-0000-7000-8000-00000000b202");
    assert_eq!(
        verify(&claims, "expected"),
        Err(TokenExchangeError::Binding)
    );
    claims["organization_id"] = json!("019f0000-0000-7000-8000-00000000b201");
    assert_eq!(verify(&claims, "other"), Err(TokenExchangeError::Binding));
    assert_eq!(verify(&claims, "expected"), Ok(1900000300));
}
