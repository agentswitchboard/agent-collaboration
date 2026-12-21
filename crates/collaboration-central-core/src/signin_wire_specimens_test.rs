use super::{
    AuthorizationRevision, AuthorizationRevisionAcknowledgement, DecideDeviceLogin, Deserialize,
    MachineAccessTokenClaims, MachineAccessTokenHeader, MachineTokenClaims, MachineTokenDecision,
    OrganizationStampClaims, OrganizationStampHeader, PersonLinkClaims, Serialize, UnixMillis,
    UnixSeconds, WirePhase, WireSpecimen, core_reply, core_request,
};
use crate::person_request::signed_claims_specimens;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn wire_specimen(label: impl Into<String>, phase: WirePhase, value: Value) -> WireSpecimen {
    WireSpecimen {
        label: label.into(),
        phase,
        value,
    }
}

fn serde_roundtrip<Contract: DeserializeOwned + serde::Serialize>(value: Value) -> Value {
    let decoded: Contract = serde_json::from_value(value).unwrap();
    serde_json::to_value(decoded).unwrap()
}

fn checked_binding<Contract: DeserializeOwned + serde::Serialize>(
    name: &'static str,
    accepted: Value,
    producer: Value,
    invalid: Value,
    invalid_phase: WirePhase,
) -> (&'static str, Vec<WireSpecimen>, WireSpecimen) {
    assert_eq!(
        serde_roundtrip::<Contract>(accepted.clone()),
        producer,
        "{name}"
    );
    assert_eq!(
        serde_roundtrip::<Contract>(producer.clone()),
        producer,
        "{name}"
    );
    assert!(
        serde_json::from_value::<Contract>(invalid.clone()).is_err(),
        "reader accepted malformed {name}"
    );
    (
        name,
        vec![
            wire_specimen(format!("{name} produced payload"), Serialize, producer),
            wire_specimen(format!("{name} accepted payload"), Deserialize, accepted),
        ],
        wire_specimen(format!("malformed {name}"), invalid_phase, invalid),
    )
}

fn fleet_signed_bindings() -> [(&'static str, Vec<WireSpecimen>, WireSpecimen); 5] {
    let stamp_header = json!({"typ":"fleet-organization-stamp+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"});
    let mut invalid_stamp_header = stamp_header.clone();
    invalid_stamp_header["kid"] = json!(10);
    let stamp_first = json!({
        "purpose":"fleet-organization-stamp", "version":1, "iss":"https://issuer.example",
        "aud":"central", "sub":"019a3dce-2000-7000-8000-000000000001",
        "organization_id":"019a3dce-2000-7000-8000-000000000001", "iat":1793448000,
        "exp":1793448600
    });
    assert_eq!(
        serde_roundtrip::<OrganizationStampClaims>(stamp_first.clone()),
        stamp_first
    );
    let mut stamp_renewal = stamp_first.clone();
    stamp_renewal["replaces"] = json!("a".repeat(128));
    let mut invalid_stamp_renewal = stamp_renewal.clone();
    invalid_stamp_renewal["replaces"] = Value::Null;
    let mut stamp_binding = checked_binding::<OrganizationStampClaims>(
        "OrganizationStampClaims",
        stamp_renewal.clone(),
        stamp_renewal,
        invalid_stamp_renewal,
        Deserialize,
    );
    stamp_binding.1.extend([
        wire_specimen(
            "initial stamp producer omits replaces",
            Serialize,
            stamp_first.clone(),
        ),
        wire_specimen(
            "initial stamp reader accepts omitted replaces",
            Deserialize,
            stamp_first,
        ),
    ]);

    let machine_header =
        json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"});
    let mut invalid_machine_header = machine_header.clone();
    invalid_machine_header
        .as_object_mut()
        .unwrap()
        .remove("typ");
    let machine_producer = json!({
        "iss":"https://issuer.example", "aud":"central", "iat":1793448000, "exp":1793448600,
        "client_id":"019a3dce-2000-7000-8000-000000000002", "azp":"019a3dce-2000-7000-8000-000000000002",
        "principal":{"kind":"machine","machine_id":"019a3dce-2000-7000-8000-000000000003","enrollment_id":"019a3dce-2000-7000-8000-000000000002"},
        "organization_id":"019a3dce-2000-7000-8000-000000000001", "grant_expires_at":1793448600
    });
    let mut machine_reader = machine_producer.clone();
    machine_reader["sid"] = Value::Null;
    let mut invalid_machine = machine_reader.clone();
    invalid_machine["workspace_id"] = Value::Null;

    // The bearer Sign-in mints for one /ws/web or /ws/cli upgrade: one audience
    // string (never an array), its session id and a per-route token profile.
    let person_link = json!({
        "iss":"https://issuer.example", "aud":"central-ws-cli",
        "sub":"019a3dce-2000-7000-8000-000000000004", "sid":"019a3dce-2000-7000-8000-000000000005",
        "iat":1793448000, "exp":1793448059, "jti":"019a3dce-2000-7000-8000-000000000006",
        "token_profile":"person-ws-cli", "organization_id":"019a3dce-2000-7000-8000-000000000001",
        "authorization_subject_id":"019a3dce-2000-7000-8000-000000000007",
        "person_revision":4, "organization_revision":3, "permission_policy_digest":"a".repeat(128),
        "permissions":["organization:view", "workspace:create"],
        "session_expires_at_ms":1793451600000_i64, "authorization_snapshot_at_ms":1793448000000_i64,
        "authorization_snapshot_valid_until_ms":1793448300000_i64,
        "second_factor_at":1793447940, "second_factor_method":"totp"
    });
    let mut gateway = person_link.clone();
    gateway["token_profile"] = json!("person-ws-tui-gateway");
    gateway["target_machine_id"] = json!("019a3dce-2000-7000-8000-000000000008");
    let mut invalid_person_link = person_link.clone();
    invalid_person_link["aud"] = json!(["central-ws-cli"]);

    [
        checked_binding::<OrganizationStampHeader>(
            "OrganizationStampHeader",
            stamp_header.clone(),
            stamp_header,
            invalid_stamp_header,
            Deserialize,
        ),
        stamp_binding,
        checked_binding::<MachineAccessTokenHeader>(
            "MachineAccessTokenHeader",
            machine_header.clone(),
            machine_header,
            invalid_machine_header,
            Deserialize,
        ),
        checked_binding::<MachineAccessTokenClaims>(
            "MachineAccessTokenClaims",
            machine_reader,
            machine_producer,
            invalid_machine,
            Deserialize,
        ),
        {
            let mut binding = checked_binding::<PersonLinkClaims>(
                "PersonLinkClaims",
                person_link.clone(),
                person_link,
                invalid_person_link,
                Deserialize,
            );
            assert_eq!(
                serde_roundtrip::<PersonLinkClaims>(gateway.clone()),
                gateway
            );
            binding.1.extend([
                wire_specimen("gateway produced payload", Serialize, gateway.clone()),
                wire_specimen("gateway accepted payload", Deserialize, gateway),
            ]);
            binding
        },
    ]
}

pub(super) fn checked_signed_specimens(name: &str) -> Vec<WireSpecimen> {
    if let Some((_, produced, accepted, _)) = signed_claims_specimens()
        .into_iter()
        .find(|binding| binding.0 == name)
    {
        return vec![
            wire_specimen(format!("{name} produced payload"), Serialize, produced),
            wire_specimen(format!("{name} accepted payload"), Deserialize, accepted),
        ];
    }
    fleet_signed_bindings()
        .into_iter()
        .find(|binding| binding.0 == name)
        .expect("signed wire binding")
        .1
}

pub(super) fn invalid_specimens() -> Vec<(&'static str, WireSpecimen)> {
    let mut grant = core_reply("MachineTokenDecision").remove(0).value;
    grant["decidedAt"] = json!("1793448000");
    let numeric = wire_specimen("grant time is a string", Serialize, grant);
    let mut grant = core_reply("MachineTokenDecision").remove(0).value;
    grant["superseded"] = Value::Null;
    let omit_only = wire_specimen(
        "serialized grant includes null superseded",
        Serialize,
        grant,
    );
    let mut device_login = core_request("DecideDeviceLogin").remove(0).value;
    device_login
        .as_object_mut()
        .unwrap()
        .remove("approverSecondFactorAt");
    let required_nullable = wire_specimen(
        "device approval omits its required nullable factor",
        Deserialize,
        device_login,
    );
    vec![
        ("MachineTokenDecision", numeric),
        ("MachineTokenDecision", omit_only),
        ("DecideDeviceLogin", required_nullable),
    ]
    .into_iter()
    .chain(
        signed_claims_specimens()
            .into_iter()
            .map(|(name, _, _, invalid)| {
                (
                    name,
                    wire_specimen(format!("malformed {name}"), Deserialize, invalid),
                )
            }),
    )
    .chain(
        fleet_signed_bindings()
            .into_iter()
            .map(|(name, _, invalid)| (name, invalid)),
    )
    .chain([(
        "FleetPermission",
        wire_specimen(
            "unknown organization permission",
            Deserialize,
            json!("organization:unknown"),
        ),
    )])
    .collect()
}

fn check_integer<Contract: DeserializeOwned + serde::Serialize>(base: &Value, field: &str) {
    const MAXIMUM: i64 = 9_007_199_254_740_991;
    let mut input = base.clone();
    *input.pointer_mut(field).unwrap() = json!(MAXIMUM);
    assert_eq!(
        serde_roundtrip::<Contract>(input.clone()),
        input,
        "safe value at {field}"
    );
    for invalid in [MAXIMUM + 1, i64::MAX, -1] {
        *input.pointer_mut(field).unwrap() = json!(invalid);
        assert!(
            serde_json::from_value::<Contract>(input.clone()).is_err(),
            "accepted {invalid} at {field}"
        );
    }
}

pub(super) fn numeric_boundary_specimens() {
    check_integer::<UnixSeconds>(&Value::Null, "");
    check_integer::<UnixMillis>(&Value::Null, "");
    let approval = core_request("DecideDeviceLogin").remove(0).value;
    for field in ["/approverSecondFactorAt", "/codeExpiresAt"] {
        check_integer::<DecideDeviceLogin>(&approval, field);
    }
    let grant = core_reply("MachineTokenDecision").remove(0).value;
    for field in ["/decidedAt", "/grantExpiresAt"] {
        check_integer::<MachineTokenDecision>(&grant, field);
    }
    let claims = core_request("MachineTokenClaims").remove(0).value;
    check_integer::<MachineTokenClaims>(&claims, "/grant_expires_at");
    for revision in core_request("AuthorizationRevision") {
        check_integer::<AuthorizationRevision>(&revision.value, "/revision");
    }
    let acknowledgement = core_reply("AuthorizationRevisionAcknowledgement")
        .remove(0)
        .value;
    check_integer::<AuthorizationRevisionAcknowledgement>(
        &acknowledgement,
        "/acknowledgedRevision",
    );
}

pub fn fleet_permission_specimens(name: &str) -> Vec<WireSpecimen> {
    use fleet_signin::FleetPermission;
    assert_eq!(name, "FleetPermission");
    [
        FleetPermission::CreateWorkspace,
        FleetPermission::AllowMachine,
        FleetPermission::WithdrawMachine,
        FleetPermission::RemoveSession,
        FleetPermission::EnrollMachine,
        FleetPermission::RevokeMachine,
        FleetPermission::SetMachineTokenLifetime,
        FleetPermission::ViewOrganization,
        FleetPermission::ReadOrganizationAudit,
        FleetPermission::DecideApproval,
        FleetPermission::RepairWork,
        FleetPermission::JoinAnyWorkspace,
        FleetPermission::DiscoverWorkspaces,
        FleetPermission::ManageOrgWorkspaceSettings,
    ]
    .into_iter()
    .map(|permission| json!(permission.as_str()))
    .enumerate()
    .map(|(index, value)| WireSpecimen {
        phase: Deserialize,
        label: format!("{name} {}", index + 1),
        value,
    })
    .collect()
}
