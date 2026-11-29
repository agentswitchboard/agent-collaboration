use super::*;
use serde_json::json;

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
