//! Person Link specimens for inventory pages and workspace allowance receipts.

use super::{
    ListOrganizationMachines, MACHINE, OPERATION, OrganizationMachinePage,
    SetMachineWorkspaceAllowanceResult, WORKSPACE,
};
use crate::person_link_rpc::SetMachineWorkspaceAllowance;
use serde_json::{Value, json};
use std::fmt::Write as _;

pub(super) fn list_machines() -> (&'static str, Value, Value) {
    let mut connected = machine(1, json!({"kind":"connected","connectedSinceMillis":100}));
    connected["allowedWorkspaces"] = json!([
        {"workspaceId":WORKSPACE,"workspaceName":"Design","state":"active","updatedAtMillis":50},
        {"workspaceId":"019ac19f-aa00-7000-8000-000000000103","state":"active","updatedAtMillis":60}
    ]);
    let mut revoked = machine(4, json!({"kind":"unknown"}));
    revoked["state"] = json!("revoked");
    (
        "listOrganizationMachines",
        json!({"operationId":OPERATION,"after":MACHINE,"limit":4,"stateFilter":"all"}),
        json!({"machines":[
            connected,
            machine(2, json!({"kind":"offline","lastSeenAtMillis":null})),
            machine(3, json!({"kind":"offline","lastSeenAtMillis":90})),
            revoked
        ],"next":revoked["machineId"]}),
    )
}

fn machine(index: u8, presence: Value) -> Value {
    json!({
        "machineId": format!("019ac19f-aa00-7000-8000-{index:012x}"),
        "enrollmentId": format!("019ac19f-aa00-7000-8001-{index:012x}"),
        "enrollmentGeneration": 3, "label": format!("Studio {index}"), "state":"active",
        "presence":presence, "allowedWorkspaces":[], "createdAtMillis":10, "updatedAtMillis":100
    })
}

pub(super) fn withdraw_allowance() -> (&'static str, Value, Value) {
    (
        "setMachineWorkspaceAllowance",
        json!({"operationId":OPERATION,"machineId":MACHINE,"workspaceId":WORKSPACE,"state":"withdrawn"}),
        json!({"result":"applied","allowance":{
            "workspaceId":WORKSPACE,"state":"withdrawn","updatedAtMillis":100
        }}),
    )
}

pub(super) fn append_machine_variants(assignments: &mut String) {
    // The minimal request expands on encode, unlike the canonical frame fixtures.
    let minimal = json!({"operationId":OPERATION});
    let request: ListOrganizationMachines = serde_json::from_value(minimal.clone()).unwrap();
    let expanded = serde_json::to_value(request).unwrap();
    assert_eq!(
        expanded,
        json!({"operationId":OPERATION,"after":null,"limit":100,"stateFilter":"all"})
    );
    writeln!(
        assignments,
        "({minimal} satisfies Wire.ListOrganizationMachines_Deserialize);"
    )
    .unwrap();
    writeln!(
        assignments,
        "({expanded} satisfies Wire.ListOrganizationMachines_Serialize);"
    )
    .unwrap();

    let last_page = OrganizationMachinePage {
        machines: Vec::new(),
        next: None,
    };
    writeln!(
        assignments,
        "({} satisfies Wire.OrganizationMachinePage_Serialize);",
        serde_json::to_value(last_page).unwrap()
    )
    .unwrap();
    let grant = json!({
        "operationId":OPERATION,"machineId":MACHINE,"workspaceId":WORKSPACE,"state":"active"
    });
    let request: SetMachineWorkspaceAllowance = serde_json::from_value(grant.clone()).unwrap();
    assert_eq!(serde_json::to_value(request).unwrap(), grant);
    writeln!(
        assignments,
        "({grant} satisfies Wire.SetMachineWorkspaceAllowance);"
    )
    .unwrap();
    for reason in [
        json!({"kind":"secondFactorRequired","withinSeconds":900}),
        json!({"kind":"allowanceLimitReached"}),
    ] {
        let refused = json!({"result":"refused","reason":reason});
        let result: SetMachineWorkspaceAllowanceResult =
            serde_json::from_value(refused.clone()).unwrap();
        assert_eq!(serde_json::to_value(result).unwrap(), refused);
        writeln!(
            assignments,
            "({refused} satisfies Wire.SetMachineWorkspaceAllowanceResult_Serialize);"
        )
        .unwrap();
    }
}
