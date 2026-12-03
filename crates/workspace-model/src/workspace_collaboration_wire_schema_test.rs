//! Strict Serde container-shape parity tests (map-only structs/tagged enums, string-only unit enums)
//! and `WorkspaceCollaborationView` JSON Schema `oneOf` phase/metadata parity checks.
use super::{
    CanonicalWorkspacePair, CanonicalWorkspacePairParts, CollaborationCaller, CollaborationSide,
    SharedThreadCursor, SharedThreadInvitationView, SharedThreadInvitationViewParts,
    WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand, WorkspaceCollaborationOperation,
    WorkspaceCollaborationRefusal, WorkspaceCollaborationResult, WorkspaceCollaborationState,
    WorkspaceCollaborationView, WorkspaceCollaborationViewParts,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const WS_A: &str = "019f0000-0000-7000-8000-000000000001";
const WS_B: &str = "019f0000-0000-7000-8000-000000000002";
const COLLAB: &str = "019f0000-0000-7000-8000-000000000010";
const REQ: &str = "019f0000-0000-7000-8000-000000000020";
const THREAD: &str = "019f0000-0000-7000-8000-000000000030";
const PERSON_A: &str = "019f0000-0000-7000-8000-000000000041";
const PERSON_B: &str = "019f0000-0000-7000-8000-000000000042";
const T0: &str = "2026-12-03T10:00:00Z";
const T1: &str = "2026-12-03T10:05:00Z";
const T2: &str = "2026-12-03T10:10:00Z";

fn assert_rejects<T: DeserializeOwned + std::fmt::Debug>(cases: &[Value]) {
    for case in cases {
        assert!(
            serde_json::from_value::<T>(case.clone()).is_err(),
            "{} must reject non-schema container shape: {case}",
            std::any::type_name::<T>()
        );
    }
}

fn proposed_view() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "proposed",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": null,
        "acceptedByPersonId": null,
        "acceptedAt": null,
        "revokedByWorkspaceId": null,
        "revokedByPersonId": null,
        "revokedAt": null,
        "createdAt": T0,
        "updatedAt": T0,
    })
}

fn active_view() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "active",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": WS_B,
        "acceptedByPersonId": PERSON_B,
        "acceptedAt": T1,
        "revokedByWorkspaceId": null,
        "revokedByPersonId": null,
        "revokedAt": null,
        "createdAt": T0,
        "updatedAt": T1,
    })
}

fn revoked_from_proposed_view() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "revoked",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": null,
        "acceptedByPersonId": null,
        "acceptedAt": null,
        "revokedByWorkspaceId": WS_B,
        "revokedByPersonId": PERSON_B,
        "revokedAt": T1,
        "createdAt": T0,
        "updatedAt": T1,
    })
}

fn revoked_from_active_view() -> Value {
    json!({
        "collaborationId": COLLAB,
        "workspaceAId": WS_A,
        "workspaceBId": WS_B,
        "state": "revoked",
        "proposedByWorkspaceId": WS_A,
        "proposedByPersonId": PERSON_A,
        "acceptedByWorkspaceId": WS_B,
        "acceptedByPersonId": PERSON_B,
        "acceptedAt": T1,
        "revokedByWorkspaceId": WS_A,
        "revokedByPersonId": PERSON_A,
        "revokedAt": T2,
        "createdAt": T0,
        "updatedAt": T2,
    })
}

#[test]
fn unit_enums_accept_only_strings_and_reject_wrapped_objects_or_arrays() {
    assert_rejects::<WorkspaceCollaborationState>(&[
        json!({"proposed": null}),
        json!({"active": null}),
        json!({"revoked": null}),
        json!(["proposed"]),
        json!(0),
        json!(null),
        json!(true),
    ]);
    assert_rejects::<CollaborationSide>(&[
        json!({"sideA": null}),
        json!({"sideB": null}),
        json!(["sideA"]),
        json!(0),
        json!(null),
    ]);
}

#[test]
fn wire_structs_and_tagged_enums_reject_positional_json_arrays_and_scalars() {
    assert_rejects::<CanonicalWorkspacePair>(&[json!([WS_A, WS_B]), json!(WS_A), json!(null)]);
    assert_rejects::<CanonicalWorkspacePairParts>(&[json!([WS_A, WS_B]), json!(42)]);

    let collab_array = json!([
        COLLAB, WS_A, WS_B, "proposed", WS_A, PERSON_A, null, null, null, null, null, null, T0, T0
    ]);
    assert_rejects::<WorkspaceCollaborationView>(&[collab_array.clone(), json!("proposed")]);
    assert_rejects::<WorkspaceCollaborationViewParts>(&[collab_array, json!(null)]);

    let invite_array = json!([WS_A, THREAD, WS_B, COLLAB, PERSON_A, T1]);
    assert_rejects::<SharedThreadInvitationView>(&[invite_array.clone(), json!(123)]);
    assert_rejects::<SharedThreadInvitationViewParts>(&[invite_array, json!(false)]);

    assert_rejects::<SharedThreadCursor>(&[
        json!([THREAD, WS_A, WS_B]),
        json!(THREAD),
        json!(42),
        json!(null),
    ]);

    assert_rejects::<CollaborationCaller>(&[
        json!(["person", PERSON_A]),
        json!([PERSON_A]),
        json!("person"),
    ]);

    let cmd_array = json!([
        {"kind": "person", "personId": PERSON_A},
        {"kind": "propose", "requestId": REQ, "proposingWorkspaceId": WS_A, "peerWorkspaceId": WS_B}
    ]);
    assert_rejects::<WorkspaceCollaborationCommand>(&[cmd_array, json!(null)]);

    assert_rejects::<WorkspaceCollaborationOperation>(&[
        json!(["propose", REQ, WS_A, WS_B]),
        json!(["list", WS_A, null, 50, null]),
        json!("list"),
    ]);

    assert_rejects::<WorkspaceCollaborationAnswer>(&[
        json!(["proposed", REQ, proposed_view()]),
        json!(["listed", 50, null, [], null]),
        json!(null),
    ]);

    assert_rejects::<WorkspaceCollaborationRefusal>(&[
        json!(["personCallerRequired"]),
        json!(["requestIdReused"]),
        json!(["sameWorkspaceNotAllowed", WS_A]),
        json!(["workspaceNotFound", WS_A]),
        json!("personCallerRequired"),
    ]);

    assert_rejects::<WorkspaceCollaborationResult>(&[
        json!(["conflict"]),
        json!(["centralUnavailable"]),
        json!(["outcomeUnknown"]),
        json!(["refused", {"kind": "personCallerRequired"}]),
        json!("conflict"),
    ]);
}

/// Evaluates whether `instance` satisfies one closed `WorkspaceCollaborationView` `oneOf` branch.
fn matches_view_branch(branch: &Value, instance: &Value) -> bool {
    let Some(obj) = instance.as_object() else {
        return false;
    };
    let required = branch["required"].as_array().unwrap();
    let props = branch["properties"].as_object().unwrap();

    if branch["additionalProperties"] == json!(false) && obj.keys().any(|k| !props.contains_key(k))
    {
        return false;
    }
    for req_key in required {
        let key = req_key.as_str().unwrap();
        if !obj.contains_key(key) {
            return false;
        }
    }
    for (key, prop_schema) in props {
        let Some(val) = obj.get(key) else {
            continue;
        };
        if let Some(expected_const) = prop_schema.get("const") {
            if val != expected_const {
                return false;
            }
        } else if prop_schema.get("type") == Some(&json!("null")) {
            if !val.is_null() {
                return false;
            }
        } else if !val.is_string() {
            // Non-null fields in all 4 branches reference UUIDv7 or RFC 3339 string schemas.
            return false;
        }
    }
    true
}

fn without_keys(mut value: Value, keys: &[&str]) -> Value {
    let map = value.as_object_mut().unwrap();
    for key in keys {
        map.remove(*key);
    }
    value
}

#[test]
fn collaboration_view_json_schema_enforces_all_four_lifecycle_branches() {
    let schema = serde_json::to_value(schemars::schema_for!(WorkspaceCollaborationView)).unwrap();
    let branches = schema["oneOf"]
        .as_array()
        .expect("WorkspaceCollaborationView schema must use oneOf");
    assert_eq!(branches.len(), 4);

    let required_counts: Vec<usize> = branches
        .iter()
        .map(|branch| {
            assert_eq!(branch["type"], json!("object"));
            assert_eq!(branch["additionalProperties"], json!(false));
            assert!(branch["properties"]["workspaceAId"].is_object());
            assert!(branch["properties"]["workspaceBId"].is_object());
            branch["required"].as_array().unwrap().len()
        })
        .collect();
    assert_eq!(required_counts, vec![8, 11, 11, 14]);

    let accept_keys = ["acceptedByWorkspaceId", "acceptedByPersonId", "acceptedAt"];
    let revoke_keys = ["revokedByWorkspaceId", "revokedByPersonId", "revokedAt"];
    let all_optional_keys = [
        "acceptedByWorkspaceId",
        "acceptedByPersonId",
        "acceptedAt",
        "revokedByWorkspaceId",
        "revokedByPersonId",
        "revokedAt",
    ];

    // Every valid lifecycle fixture (with nulls OR omitted inactive keys) matches exactly 1 branch
    // AND decodes cleanly in Rust.
    for valid in [
        proposed_view(),
        without_keys(proposed_view(), &all_optional_keys),
        active_view(),
        without_keys(active_view(), &revoke_keys),
        revoked_from_proposed_view(),
        without_keys(revoked_from_proposed_view(), &accept_keys),
        revoked_from_active_view(),
    ] {
        assert!(
            serde_json::from_value::<WorkspaceCollaborationView>(valid.clone()).is_ok(),
            "Rust decode must accept valid view: {valid}"
        );
        let matches = branches
            .iter()
            .filter(|branch| matches_view_branch(branch, &valid))
            .count();
        assert_eq!(
            matches, 1,
            "valid view must match exactly 1 branch: {valid}"
        );
    }

    // Every lifecycle-invalid, missing-required, or container-invalid fixture matches 0 branches
    // AND is rejected by Rust decode.
    let mut active_null_accept = proposed_view();
    active_null_accept["state"] = json!("active");

    let mut proposed_with_accept = active_view();
    proposed_with_accept["state"] = json!("proposed");

    let mut proposed_with_revoke = revoked_from_proposed_view();
    proposed_with_revoke["state"] = json!("proposed");

    let mut active_with_revoke = revoked_from_active_view();
    active_with_revoke["state"] = json!("active");

    let mut revoked_without_revoke = active_view();
    revoked_without_revoke["state"] = json!("revoked");

    let mut partial_accept = active_view();
    partial_accept["acceptedAt"] = Value::Null;

    let mut partial_revoke = revoked_from_active_view();
    partial_revoke["revokedByPersonId"] = Value::Null;

    let mut extra_field = proposed_view();
    extra_field["unexpected"] = json!(true);

    let mut missing_field = proposed_view();
    missing_field.as_object_mut().unwrap().remove("updatedAt");

    let mut invalid_cases = vec![
        active_null_accept,
        proposed_with_accept,
        proposed_with_revoke,
        active_with_revoke,
        revoked_without_revoke,
        partial_accept,
        partial_revoke,
        extra_field,
        missing_field,
        json!([COLLAB, WS_A, WS_B]),
    ];
    for key in accept_keys {
        invalid_cases.push(without_keys(active_view(), &[key]));
    }
    for key in revoke_keys {
        invalid_cases.push(without_keys(revoked_from_proposed_view(), &[key]));
        invalid_cases.push(without_keys(revoked_from_active_view(), &[key]));
    }

    for invalid in invalid_cases {
        assert!(
            serde_json::from_value::<WorkspaceCollaborationView>(invalid.clone()).is_err(),
            "Rust decode must reject invalid view: {invalid}"
        );
        let matches = branches
            .iter()
            .filter(|branch| matches_view_branch(branch, &invalid))
            .count();
        assert_eq!(
            matches, 0,
            "invalid view must match 0 schema branches: {invalid}"
        );
    }
}
