use super::*;
use serde_json::json;
#[test]
fn only_the_requested_org_machine_and_gateway_profile_cross_the_broker_boundary() {
    let org = "019a3dce-2000-7000-8000-000000000001";
    let machine = "019a3dce-2000-7000-8000-000000000002";
    let target=FleetTarget::from_json(json!({"organizationId":org,"issuer":"https://auth.example","centralAdminAudience":"https://central.example","centralPublicOrigin":"https://central.example","ownerFleetCliClientId":"client"}).to_string().as_bytes()).unwrap();
    assert_eq!(
        target.tui_gateway_ws_token_url().path(),
        format!("/api/fleet/organizations/{org}/ws/tui-gateway-token")
    );
    let claims = json!({"organization_id":org,"target_machine_id":machine,"token_profile":"person-ws-tui-gateway","sub":"019a3dce-2000-7000-8000-000000000003","jti":"019a3dce-2000-7000-8000-000000000004"});
    let check = |body: &serde_json::Value| {
        GatewayUpgrade::validate(
            CliWsUpgrade {
                token: Zeroizing::new(format!(
                    "e30.{}.c2ln",
                    URL_SAFE_NO_PAD.encode(body.to_string())
                )),
                url: format!("wss://central.example/v1/organizations/{org}/ws/cli")
                    .parse()
                    .unwrap(),
            },
            &target,
            &machine.parse().unwrap(),
        )
    };
    assert_eq!(
        check(&claims).unwrap().target_machine_id.to_string(),
        machine
    );
    for (field, value) in [
        ("organization_id", machine),
        ("target_machine_id", org),
        ("token_profile", "person-ws-cli"),
        ("sub", "bad"),
        ("jti", "019a3dce-2000-4000-8000-000000000004"),
    ] {
        let mut invalid = claims.clone();
        invalid[field] = json!(value);
        assert!(check(&invalid).is_err(), "{field}");
    }
}
