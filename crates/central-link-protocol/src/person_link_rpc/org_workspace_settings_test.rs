use super::super::closed_wire_test_support::{
    OPERATION, WORKSPACE, assert_closed_round_trip, assert_refused, parse,
};
use super::{
    FieldPatch, OrgWorkspaceTargetState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsRefusal, UpdateOrgWorkspaceSettingsReply,
};
use crate::person_link_rpc::{OrganizationWorkspace, OrganizationWorkspaceState};
use serde_json::json;
use std::num::NonZeroU32;

/// The three patch forms stay distinct on the wire, so "leave it" and "clear
/// it" can never be confused.
#[test]
fn a_field_patch_says_unchanged_set_or_clear_explicitly() {
    let cases = [
        (
            FieldPatch::<String>::Unchanged {},
            json!({"patch": "unchanged"}),
        ),
        (
            FieldPatch::Set {
                value: "Release machines".to_owned(),
            },
            json!({"patch": "set", "value": "Release machines"}),
        ),
        (FieldPatch::Clear {}, json!({"patch": "clear"})),
    ];
    for (patch, wire) in &cases {
        assert_closed_round_trip(patch, wire);
    }
    for wire in [
        json!(null),
        json!("unchanged"),
        json!({"patch": "set"}),
        json!({"patch": "clear", "value": "x"}),
        json!(["set", "x"]),
    ] {
        assert_refused::<FieldPatch<String>>(&wire);
    }
}

#[test]
fn an_org_settings_update_has_its_closed_camel_case_wire() {
    let renamed = UpdateOrgWorkspaceSettings {
        operation_id: parse(OPERATION),
        workspace_id: parse(WORKSPACE),
        name: Some(parse("Release")),
        description: FieldPatch::Clear {},
        target_state: Some(OrgWorkspaceTargetState::Archived),
    };
    assert_closed_round_trip(
        &renamed,
        &json!({
            "operationId": OPERATION,
            "workspaceId": WORKSPACE,
            "name": "Release",
            "description": {"patch": "clear"},
            "targetState": "archived",
        }),
    );
    let describe_only = UpdateOrgWorkspaceSettings {
        operation_id: parse(OPERATION),
        workspace_id: parse(WORKSPACE),
        name: None,
        description: FieldPatch::Set {
            value: parse("Builds and ships"),
        },
        target_state: None,
    };
    assert_closed_round_trip(
        &describe_only,
        &json!({
            "operationId": OPERATION,
            "workspaceId": WORKSPACE,
            "name": null,
            "description": {"patch": "set", "value": "Builds and ships"},
            "targetState": null,
        }),
    );
    let base = json!({
        "operationId": OPERATION,
        "workspaceId": WORKSPACE,
        "name": null,
        "description": {"patch": "unchanged"},
        "targetState": null,
    });
    for (field, invalid) in [
        // Names follow the create bounds: trimmed, 1 to 256 bytes.
        ("name", json!(" Release")),
        ("name", json!("")),
        ("name", json!("x".repeat(257))),
        (
            "description",
            json!({"patch": "set", "value": "x".repeat(2049)}),
        ),
        ("targetState", json!("archiving")),
    ] {
        let mut wire = base.clone();
        wire[field] = invalid;
        assert_refused::<UpdateOrgWorkspaceSettings>(&wire);
    }
    let mut missing_state = base;
    missing_state.as_object_mut().unwrap().remove("targetState");
    assert_refused::<UpdateOrgWorkspaceSettings>(&missing_state);
}

/// The reply carries directory metadata only; nothing about join activity.
#[test]
fn every_org_settings_reply_and_refusal_has_its_closed_camel_case_wire() {
    let workspace = OrganizationWorkspace {
        workspace_id: parse(WORKSPACE),
        name: parse("Release"),
        description: parse(""),
        state: OrganizationWorkspaceState::Archived,
    };
    assert_closed_round_trip(
        &UpdateOrgWorkspaceSettingsReply::Updated { workspace },
        &json!({
            "result": "updated",
            "workspace": {"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "archived"},
        }),
    );
    use UpdateOrgWorkspaceSettingsRefusal as Refusal;
    let cases = [
        (Refusal::NotPermitted {}, json!({"kind": "notPermitted"})),
        (
            Refusal::SecondFactorRequired {
                within_seconds: NonZeroU32::new(900).unwrap(),
            },
            json!({"kind": "secondFactorRequired", "withinSeconds": 900}),
        ),
        (
            Refusal::WorkspaceNotFound {},
            json!({"kind": "workspaceNotFound"}),
        ),
        (Refusal::EmptyPatch {}, json!({"kind": "emptyPatch"})),
        (Refusal::NameInUse {}, json!({"kind": "nameInUse"})),
        (
            Refusal::InvalidStateTransition {},
            json!({"kind": "invalidStateTransition"}),
        ),
        (
            Refusal::OperationConflict {},
            json!({"kind": "operationConflict"}),
        ),
    ];
    for (refusal, wire) in &cases {
        assert_closed_round_trip(refusal, wire);
        assert_closed_round_trip(
            &UpdateOrgWorkspaceSettingsReply::Refused {
                reason: refusal.clone(),
            },
            &json!({"result": "refused", "reason": wire}),
        );
    }
    assert_refused::<UpdateOrgWorkspaceSettingsReply>(&json!({
        "result": "updated",
        "workspace": {"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "archived"},
        "supersededJoinRequests": 2,
    }));
}
