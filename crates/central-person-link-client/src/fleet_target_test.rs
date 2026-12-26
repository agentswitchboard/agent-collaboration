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

/// Wrong behavior rejected: the Person link address drops the origin's port, keeps its scheme,
/// or names another organization.
#[test]
fn the_person_link_opens_at_the_targets_own_central_and_organization() {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://signin.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000b201",
            "centralAdminAudience":"https://central.example.invalid/admin",
            "centralPublicOrigin":"https://central.example.invalid:8443",
            "ownerFleetCliClientId":"owner"
        }))
        .unwrap(),
    )
    .unwrap();

    assert_eq!(
        target.person_link_url().map(String::from).as_deref(),
        Some(
            "wss://central.example.invalid:8443/v1/organizations/019f0000-0000-7000-8000-00000000b201/ws/cli"
        )
    );
}

#[test]
fn device_start_ignores_legacy_redirect_even_when_malformed() {
    let mut document = json!({
        "issuer":"https://signin.example.invalid:8443",
        "organizationId":"019f0000-0000-7000-8000-00000000b201",
        "centralAdminAudience":"https://central.example.invalid/admin",
        "centralPublicOrigin":"https://central.example.invalid",
        "ownerFleetCliClientId":"owner"
    });
    for legacy in [
        None,
        Some(json!("http://127.0.0.1/callback")),
        Some(json!({"invalid": true})),
    ] {
        if let Some(value) = legacy {
            document["ownerCliRedirectUri"] = value;
        }
        let target = FleetTarget::from_json(&serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(
            target.device_authorization_url().as_str(),
            "https://signin.example.invalid:8443/api/auth/device/code"
        );
    }
}
