use super::*;
use serde_json::json;

const MACHINE: &str = "019ac19f-aa00-7000-8000-000000000101";
const ENROLLMENT: &str = "019ac19f-aa00-7000-8000-000000000102";
const WORKSPACE: &str = "019ac19f-aa00-7000-8000-000000000103";
const OPERATION: &str = "019ac19f-aa00-7000-8000-000000000104";

fn allowance(name: Option<&str>) -> OrganizationMachineWorkspaceAllowance {
    OrganizationMachineWorkspaceAllowance {
        workspace_id: WORKSPACE.parse().unwrap(),
        workspace_name: name.map(|name| ResourceName::try_from(name.to_owned()).unwrap()),
        state: MachineAllowanceState::Active,
        updated_at_millis: UnixMillis::try_from(1_700_000_000_500).unwrap(),
    }
}

fn machine(presence: OrganizationMachinePresence) -> OrganizationMachine {
    OrganizationMachine {
        machine_id: MACHINE.parse().unwrap(),
        enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
        enrollment_generation: NonZeroU64::new(3).unwrap(),
        label: "Studio Mac".to_owned(),
        state: OrganizationMachineState::Active,
        presence,
        allowed_workspaces: vec![allowance(Some("Design")), allowance(None)],
        created_at_millis: UnixMillis::try_from(1_700_000_000_000).unwrap(),
        updated_at_millis: UnixMillis::try_from(1_700_000_000_900).unwrap(),
    }
}

#[test]
fn a_machine_page_serializes_the_ui_field_names_null_next_and_omitted_workspace_name() {
    // Arrange
    let page = OrganizationMachinePage {
        machines: vec![machine(OrganizationMachinePresence::Unknown {})],
        next: None,
    };

    // Act
    let encoded = serde_json::to_value(&page).unwrap();

    // Assert
    assert_eq!(
        encoded,
        json!({
            "machines": [{
                "machineId": MACHINE,
                "enrollmentId": ENROLLMENT,
                "enrollmentGeneration": 3,
                "label": "Studio Mac",
                "state": "active",
                "presence": {"kind": "unknown"},
                "allowedWorkspaces": [
                    {"workspaceId": WORKSPACE, "workspaceName": "Design", "state": "active", "updatedAtMillis": 1_700_000_000_500_i64},
                    {"workspaceId": WORKSPACE, "state": "active", "updatedAtMillis": 1_700_000_000_500_i64},
                ],
                "createdAtMillis": 1_700_000_000_000_i64,
                "updatedAtMillis": 1_700_000_000_900_i64,
            }],
            "next": null,
        })
    );
    assert_eq!(
        serde_json::from_value::<OrganizationMachinePage>(encoded).unwrap(),
        page
    );
}

#[test]
fn every_presence_kind_round_trips_with_the_ui_field_names() {
    // Arrange
    let cases = [
        (
            OrganizationMachinePresence::Connected {
                connected_since_millis: UnixMillis::try_from(5).unwrap(),
            },
            json!({"kind": "connected", "connectedSinceMillis": 5}),
        ),
        (
            OrganizationMachinePresence::Offline {
                last_seen_at_millis: None,
            },
            json!({"kind": "offline", "lastSeenAtMillis": null}),
        ),
        (
            OrganizationMachinePresence::Offline {
                last_seen_at_millis: Some(UnixMillis::try_from(9).unwrap()),
            },
            json!({"kind": "offline", "lastSeenAtMillis": 9}),
        ),
        (
            OrganizationMachinePresence::Unknown {},
            json!({"kind": "unknown"}),
        ),
    ];

    for (presence, expected) in cases {
        // Act
        let encoded = serde_json::to_value(presence).unwrap();

        // Assert
        assert_eq!(encoded, expected);
        assert_eq!(
            serde_json::from_value::<OrganizationMachinePresence>(encoded).unwrap(),
            presence
        );
    }
    // The offline time is nullable, never omitted.
    assert!(
        serde_json::from_value::<OrganizationMachinePresence>(json!({"kind": "offline"})).is_err()
    );
}

#[test]
fn a_list_request_defaults_omitted_fields_and_accepts_a_null_cursor() {
    // Arrange
    let minimal = json!({"operationId": OPERATION});
    let null_cursor = json!({"operationId": OPERATION, "after": null});
    let full =
        json!({"operationId": OPERATION, "after": MACHINE, "limit": 7, "stateFilter": "revoked"});

    // Act
    let minimal: ListOrganizationMachines = serde_json::from_value(minimal).unwrap();
    let null_cursor: ListOrganizationMachines = serde_json::from_value(null_cursor).unwrap();
    let full: ListOrganizationMachines = serde_json::from_value(full).unwrap();

    // Assert
    assert_eq!(minimal.after, None);
    assert_eq!(u16::from(minimal.limit), PERSON_MACHINE_PAGE_LIMIT);
    assert_eq!(minimal.state_filter, OrganizationMachineStateFilter::All);
    assert_eq!(null_cursor.after, None);
    assert_eq!(full.after, Some(MACHINE.parse().unwrap()));
    assert_eq!(u16::from(full.limit), 7);
    assert_eq!(full.state_filter, OrganizationMachineStateFilter::Revoked);
    assert_eq!(
        serde_json::to_value(&full).unwrap(),
        json!({"operationId": OPERATION, "after": MACHINE, "limit": 7, "stateFilter": "revoked"})
    );
}

#[test]
fn requests_refuse_unknown_fields_out_of_range_limits_and_unknown_states() {
    // Arrange
    let refused_lists = [
        json!({"operationId": OPERATION, "extra": true}),
        json!({"operationId": OPERATION, "limit": 0}),
        json!({"operationId": OPERATION, "limit": 101}),
        json!({"operationId": OPERATION, "stateFilter": "pending"}),
        json!({"limit": 5}),
    ];
    let refused_sets = [
        json!({"operationId": OPERATION, "machineId": MACHINE, "workspaceId": WORKSPACE, "state": "revoked"}),
        json!({"operationId": OPERATION, "machineId": MACHINE, "workspaceId": WORKSPACE, "state": "active", "extra": 1}),
        json!({"operationId": OPERATION, "machineId": MACHINE, "state": "active"}),
    ];

    // Act and Assert
    for body in refused_lists {
        assert!(
            serde_json::from_value::<ListOrganizationMachines>(body.clone()).is_err(),
            "{body}"
        );
    }
    for body in refused_sets {
        assert!(
            serde_json::from_value::<SetMachineWorkspaceAllowance>(body.clone()).is_err(),
            "{body}"
        );
    }
    assert!(PersonMachinePageLimit::try_from(100).is_ok());
    assert_eq!(
        PersonMachinePageLimit::try_from(101),
        Err(InvalidPersonMachinePageLimit)
    );
}

#[test]
fn set_allowance_requests_and_every_result_round_trip_with_tagged_shapes() {
    // Arrange
    let request = json!({"operationId": OPERATION, "machineId": MACHINE, "workspaceId": WORKSPACE, "state": "withdrawn"});
    let applied = SetMachineWorkspaceAllowanceResult::Applied {
        allowance: allowance(Some("Design")),
    };
    let refusals = [
        (
            SetMachineWorkspaceAllowanceRefusal::NotPermitted {},
            json!({"kind": "notPermitted"}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::SecondFactorRequired {
                within_seconds: NonZeroU32::new(300).unwrap(),
            },
            json!({"kind": "secondFactorRequired", "withinSeconds": 300}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::MachineNotFound {},
            json!({"kind": "machineNotFound"}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::MachineRevoked {},
            json!({"kind": "machineRevoked"}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::WorkspaceNotFound {},
            json!({"kind": "workspaceNotFound"}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::WorkspaceNotActive {},
            json!({"kind": "workspaceNotActive"}),
        ),
        (
            SetMachineWorkspaceAllowanceRefusal::Conflict {},
            json!({"kind": "conflict"}),
        ),
    ];

    // Act
    let decoded: SetMachineWorkspaceAllowance = serde_json::from_value(request.clone()).unwrap();

    // Assert
    assert_eq!(decoded.state, MachineAllowanceState::Withdrawn);
    assert_eq!(serde_json::to_value(&decoded).unwrap(), request);
    assert_eq!(
        serde_json::to_value(&applied).unwrap(),
        json!({"result": "applied", "allowance": {
            "workspaceId": WORKSPACE, "workspaceName": "Design", "state": "active", "updatedAtMillis": 1_700_000_000_500_i64
        }})
    );
    for (reason, expected) in refusals {
        let refused = SetMachineWorkspaceAllowanceResult::Refused { reason };
        let encoded = serde_json::to_value(&refused).unwrap();
        assert_eq!(encoded, json!({"result": "refused", "reason": expected}));
        assert_eq!(
            serde_json::from_value::<SetMachineWorkspaceAllowanceResult>(encoded).unwrap(),
            refused
        );
    }
}

#[test]
fn a_machine_refuses_unknown_fields_and_a_zero_generation() {
    // Arrange
    let mut encoded =
        serde_json::to_value(machine(OrganizationMachinePresence::Unknown {})).unwrap();
    let mut zero_generation = encoded.clone();
    zero_generation["enrollmentGeneration"] = json!(0);
    encoded["presence"] = json!({"kind": "unknown", "extra": 1});

    // Act and Assert
    assert!(serde_json::from_value::<OrganizationMachine>(encoded).is_err());
    assert!(serde_json::from_value::<OrganizationMachine>(zero_generation).is_err());
}
