use super::*;
use serde_json::json;

#[test]
fn cli_mint_response_requires_exact_fields_and_a_credential_free_wss_url() {
    let organization = fleet_identity_protocol::OrganizationId::try_from(
        "019f0000-0000-7000-8000-00000000b201".to_owned(),
    )
    .unwrap();
    let path = format!("/v1/organizations/{}/ws/cli", organization.as_str());
    let expected = format!("wss://central.example.invalid{path}");
    let valid = json!({"token":"abc.def.xyz", "url":expected});
    let decode = |body: serde_json::Value| {
        CliWsUpgrade::decode(&serde_json::to_vec(&body).unwrap(), &organization)
    };
    let upgrade = decode(valid).unwrap();
    assert_eq!(upgrade.url.as_str(), expected);
    assert_eq!(upgrade.token.as_str(), "abc.def.xyz");

    for url in [
        format!("ws://127.0.0.1{path}"),
        format!("wss://@central.example.invalid{path}"),
        format!("wss://user:password@central.example.invalid{path}"),
        format!("{expected}?extra=1"),
        format!("{expected}#fragment"),
        format!("wss://central.example.invalid/alternate/..{path}"),
        "wss://central.example.invalid/v1/organizations/019f0000-0000-7000-8000-00000000b202/ws/cli".to_owned(),
    ] {
        assert!(matches!(decode(json!({"token":"abc.def.xyz", "url":url})), Err(PersonLinkError::InvalidMintResponse)), "{url}");
    }
    assert!(matches!(
        decode(json!({"token":"", "url":expected})),
        Err(PersonLinkError::InvalidMintResponse)
    ));
    assert!(matches!(
        decode(json!({"token":"abc.def.xyz", "url":expected, "extra":true})),
        Err(PersonLinkError::InvalidMintResponse)
    ));
}
