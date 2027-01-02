use super::WorkspaceOperation;

#[test]
fn older_board_rows_read_as_open_and_unordered_but_invalid_status_is_refused() {
    let key = "01890f2e-7b4c-7cc0-98c4-000000000001";
    let mut legacy = serde_json::json!({"deliverableId":key, "projectId":key, "title":"Work"});
    let delivery: crate::Deliverable = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(delivery.status, crate::WorkStatus::Open);
    assert_eq!(serde_json::to_value(delivery).unwrap(), legacy);
    legacy["status"] = serde_json::json!("unknown");
    assert!(serde_json::from_value::<crate::Deliverable>(legacy).is_err());

    let legacy = serde_json::json!({"initiativeId":key, "name":"Plan", "description":"Example", "status":"open"});
    let initiative: crate::Initiative = serde_json::from_value(legacy.clone()).unwrap();
    assert!(initiative.project_ids.is_empty());
    assert_eq!(serde_json::to_value(initiative).unwrap(), legacy);
}

#[test]
fn board_edits_preserve_project_order_and_refuse_caller_supplied_authority() {
    let first = "01890f2e-7b4c-7cc0-98c4-000000000001";
    let second = "01890f2e-7b4c-7cc0-98c4-000000000002";
    for mut input in [
        serde_json::json!({"kind":"setInitiativeProjects","initiativeId":first,"projectIds":[second, first]}),
        serde_json::json!({"kind":"updateDeliverable","deliverableId":first,"title":"Renamed"}),
        serde_json::json!({"kind":"setDeliverableStatus","deliverableId":first,"status":"onHold"}),
        serde_json::json!({"kind":"reopenThread","threadId":first}),
    ] {
        let operation: WorkspaceOperation = serde_json::from_value(input.clone()).unwrap();
        assert!(operation.is_write());
        assert_eq!(serde_json::to_value(operation).unwrap(), input);
        input["creatorMissing"] = serde_json::json!(true);
        assert!(serde_json::from_value::<WorkspaceOperation>(input).is_err());
    }
}

#[test]
fn owner_close_backlog_and_self_join_roles_are_admitted_semantic_inputs() {
    for input in [
        serde_json::json!({"kind":"closeBacklogItem","itemId":"01890f2e-7b4c-7cc0-98c4-000000000001","note":"Delivered","link":null}),
        serde_json::json!({"kind":"joinThread","threadId":"01890f2e-7b4c-7cc0-98c4-000000000002","role":"observer"}),
        serde_json::json!({"kind":"joinThread","threadId":"01890f2e-7b4c-7cc0-98c4-000000000002","role":"participant"}),
    ] {
        let operation: WorkspaceOperation = serde_json::from_value(input.clone())
            .expect("owner-approved semantic operation must decode");
        assert_eq!(serde_json::to_value(operation).unwrap(), input);
    }
}

#[test]
fn workspace_name_collision_preserves_the_typed_name_in_its_wire_refusal() {
    let name = crate::ResourceName::try_from("Research".to_owned()).unwrap();
    let refusal = crate::RefusalReason::WorkspaceNameInUse { name };
    let expected = serde_json::json!({"kind":"workspaceNameInUse","name":"Research"});

    assert_eq!(serde_json::to_value(&refusal).unwrap(), expected);
    assert_eq!(
        serde_json::from_value::<crate::RefusalReason>(expected).unwrap(),
        refusal
    );
    assert!(
        serde_json::from_value::<crate::RefusalReason>(
            serde_json::json!({"kind":"workspaceNameInUse","name":""})
        )
        .is_err()
    );
}
