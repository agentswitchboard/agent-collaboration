use super::*;
use serde_json::json;

#[test]
fn fleet_settings_require_a_canonical_https_central_origin() {
    let mut document = json!({
        "issuer":"https://signin.example.invalid",
        "organizationId":"019f0000-0000-7000-8000-00000000b201",
        "centralAdminAudience":"https://central.example.invalid/admin",
        "ownerFleetCliClientId":"owner"
    });
    let parse = |document: &serde_json::Value| {
        FleetTarget::from_json(&serde_json::to_vec(document).unwrap())
    };
    assert!(matches!(
        parse(&document),
        Err(FleetTargetError::MissingFleetSettings)
    ));
    for origin in [
        "http://central.example.invalid",
        "https://CENTRAL.example.invalid",
        "https://central.example.invalid:443",
        "https://central.example.invalid/admin",
        "https://@central.example.invalid",
        "https://central.example.invalid?",
        "https://central.example.invalid#",
    ] {
        document["centralPublicOrigin"] = json!(origin);
        assert!(
            matches!(
                parse(&document),
                Err(FleetTargetError::MissingFleetSettings)
            ),
            "{origin}"
        );
    }
    for origin in [
        "https://central.example.invalid:8443",
        "https://central.example.invalid:8443/",
    ] {
        document["centralPublicOrigin"] = json!(origin);
        assert_eq!(
            parse(&document).unwrap().central_ws_origin(),
            (Some(Host::Domain("central.example.invalid")), Some(8443))
        );
    }
}
