//! The generated workspace governance TypeScript accepts the exact wire Rust
//! writes, in both phases, and rejects the open forms Rust refuses.

use super::closed_wire_test_support::{
    CREATED_AT, EXPIRES_AT, JOIN_REQUEST, MANAGER, MEMBERSHIP, OPERATION, PERSON, UPDATED_AT,
    WORKSPACE, parse,
};
use super::{
    CallerWorkspaceMembership, FieldPatch, MembershipCursor, MyJoinRequestRecord,
    OrgWorkspaceTargetState, OrganizationWorkspace, OrganizationWorkspaceListEntry,
    OrganizationWorkspacePage, OrganizationWorkspaceState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsRefusal, UpdateOrgWorkspaceSettingsReply, WorkspaceJoinRequestOp,
    WorkspaceJoinRequestRecord, WorkspaceJoinRequestReply, WorkspaceMemberRecord,
    WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceMembershipRequest,
};
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path, process::Output};
use workspace_model::workspace_membership::{
    JoinRequestResolution, JoinRequestState, MembershipAddedVia, MembershipState, WorkspaceRole,
};

fn member() -> WorkspaceMemberRecord {
    WorkspaceMemberRecord {
        membership_id: parse(MEMBERSHIP),
        workspace_id: parse(WORKSPACE),
        person_id: parse(PERSON),
        role: WorkspaceRole::WorkspaceManager,
        state: MembershipState::Active,
        added_via: MembershipAddedVia::OwnerSelfJoin,
        added_by_person_id: parse(PERSON),
        created_at: CREATED_AT.parse().unwrap(),
        updated_at: UPDATED_AT.parse().unwrap(),
    }
}

fn positive_specimens() -> Vec<(&'static str, Value)> {
    let declined = WorkspaceJoinRequestRecord {
        join_request_id: parse(JOIN_REQUEST),
        workspace_id: parse(WORKSPACE),
        requester_person_id: parse(PERSON),
        requested_role: WorkspaceRole::WorkspaceOperator,
        note: Some(parse("release duty")),
        state: JoinRequestState::Declined,
        resolution_reason: Some(JoinRequestResolution::RequesterStandingChanged),
        decided_by_person_id: Some(parse(MANAGER)),
        decided_at: Some(UPDATED_AT.parse().unwrap()),
        expires_at: EXPIRES_AT.parse().unwrap(),
        created_at: CREATED_AT.parse().unwrap(),
        updated_at: UPDATED_AT.parse().unwrap(),
    };
    let pending = MyJoinRequestRecord {
        join_request_id: parse(JOIN_REQUEST),
        workspace_id: parse(WORKSPACE),
        requested_role: WorkspaceRole::WorkspaceOperator,
        note: None,
        state: JoinRequestState::Pending,
        resolution_reason: None,
        expires_at: EXPIRES_AT.parse().unwrap(),
        created_at: CREATED_AT.parse().unwrap(),
        updated_at: CREATED_AT.parse().unwrap(),
    };
    vec![
        (
            "WorkspaceMembershipRequest",
            wire(&WorkspaceMembershipRequest::AddMember {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                target_person_id: parse(PERSON),
                role: WorkspaceRole::WorkspaceOperator,
            }),
        ),
        (
            "WorkspaceMembershipRequest",
            wire(&WorkspaceMembershipRequest::ListMembers {
                workspace_id: parse(WORKSPACE),
                after: None,
                limit: 25.try_into().unwrap(),
            }),
        ),
        (
            "WorkspaceMembershipReply",
            wire(&WorkspaceMembershipReply::MembersPage {
                members: vec![member()],
                next: Some(MembershipCursor {
                    workspace_id: parse(WORKSPACE),
                    membership_id: parse(MEMBERSHIP),
                }),
            }),
        ),
        (
            "WorkspaceMembershipReply",
            wire(&WorkspaceMembershipReply::Refused {
                reason: WorkspaceMembershipRefusal::SecondFactorRequired {
                    within_seconds: 900.try_into().unwrap(),
                },
            }),
        ),
        (
            "WorkspaceJoinRequestOp",
            wire(&WorkspaceJoinRequestOp::RequestJoin {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                requested_role: WorkspaceRole::WorkspaceOperator,
                note: None,
            }),
        ),
        (
            "WorkspaceJoinRequestReply",
            wire(&WorkspaceJoinRequestReply::Requested { request: pending }),
        ),
        (
            "WorkspaceJoinRequestReply",
            wire(&WorkspaceJoinRequestReply::Decided {
                request: declined,
                membership: None,
            }),
        ),
        (
            "UpdateOrgWorkspaceSettings",
            wire(&UpdateOrgWorkspaceSettings {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                name: None,
                description: FieldPatch::Set {
                    value: parse("Release"),
                },
                target_state: Some(OrgWorkspaceTargetState::Archived),
            }),
        ),
        (
            "UpdateOrgWorkspaceSettingsReply",
            wire(&UpdateOrgWorkspaceSettingsReply::Updated {
                workspace: OrganizationWorkspace {
                    workspace_id: parse(WORKSPACE),
                    name: parse("Release"),
                    description: parse("Release"),
                    state: OrganizationWorkspaceState::Archived,
                },
            }),
        ),
        (
            "UpdateOrgWorkspaceSettingsReply",
            wire(&UpdateOrgWorkspaceSettingsReply::Refused {
                reason: UpdateOrgWorkspaceSettingsRefusal::EmptyPatch {},
            }),
        ),
        (
            "OrganizationWorkspacePage",
            wire(&OrganizationWorkspacePage {
                workspaces: vec![
                    OrganizationWorkspaceListEntry {
                        workspace: workspace(),
                        caller_membership: CallerWorkspaceMembership::ActiveOperator,
                    },
                    OrganizationWorkspaceListEntry {
                        workspace: workspace(),
                        caller_membership: CallerWorkspaceMembership::JoinPending,
                    },
                    OrganizationWorkspaceListEntry {
                        workspace: workspace(),
                        caller_membership: CallerWorkspaceMembership::NotMember,
                    },
                ],
                next: Some(parse(WORKSPACE)),
            }),
        ),
        (
            "OrganizationWorkspacePage",
            wire(&OrganizationWorkspacePage {
                workspaces: Vec::new(),
                next: None,
            }),
        ),
    ]
}

fn workspace() -> OrganizationWorkspace {
    OrganizationWorkspace {
        workspace_id: parse(WORKSPACE),
        name: parse("Release"),
        description: parse("Release"),
        state: OrganizationWorkspaceState::Active,
    }
}

/// Forms Rust refuses that TypeScript must refuse too: stored spellings, an
/// omitted nullable field, an internal field and a disclosure the reply never makes.
fn negative_specimens() -> Vec<(&'static str, Value)> {
    vec![
        (
            "WorkspaceMembershipRequest",
            json!({"operation": "addMember", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON, "role": "workspace_manager"}),
        ),
        (
            "WorkspaceMembershipRequest",
            json!({"operation": "listMembers", "workspaceId": WORKSPACE, "limit": 2}),
        ),
        (
            "WorkspaceMembershipReply",
            json!({"result": "member", "membership": {"membershipId": MEMBERSHIP, "workspaceId": WORKSPACE, "personId": PERSON, "role": "workspaceManager", "state": "active", "addedVia": "invite", "addedByPersonId": PERSON, "createdAt": CREATED_AT, "updatedAt": CREATED_AT, "membershipGeneration": 2}}),
        ),
        (
            "WorkspaceJoinRequestOp",
            json!({"operation": "decideJoinRequest", "operationId": OPERATION, "workspaceId": WORKSPACE, "joinRequestId": JOIN_REQUEST, "decision": "approved"}),
        ),
        (
            "UpdateOrgWorkspaceSettingsReply",
            json!({"result": "updated", "workspace": {"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "archived"}, "supersededJoinRequests": 2}),
        ),
        (
            "OrganizationWorkspacePage",
            json!({"workspaces": [{"workspace": {"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "active"}, "callerMembership": "active_manager"}], "next": null}),
        ),
        (
            "OrganizationWorkspacePage",
            json!({"workspaces": [{"workspace": {"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "active"}}], "next": null}),
        ),
        (
            "OrganizationWorkspacePage",
            json!({"workspaces": [{"workspaceId": WORKSPACE, "name": "Release", "description": "", "state": "active"}], "next": null}),
        ),
    ]
}

fn wire(message: &impl serde::Serialize) -> Value {
    serde_json::to_value(message).unwrap()
}

fn compile(filename: &str, assignments: &str) -> Output {
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let scratch = tempfile::tempdir().expect("allocate TypeScript fixture directory");
    fs::copy(
        crate_root.join("contracts/workspace-governance.ts"),
        scratch.path().join("workspace-governance.ts"),
    )
    .expect("stage wire declarations");
    let input = scratch.path().join(filename);
    fs::write(&input, assignments).expect("stage TypeScript specimens");
    std::process::Command::new("pnpm")
        .arg("--dir")
        .arg(crate_root.join("../../verification"))
        .args([
            "exec",
            "tsc",
            "--ignoreConfig",
            "--strict",
            "--exactOptionalPropertyTypes",
            "--noUncheckedIndexedAccess",
            "--verbatimModuleSyntax",
            "--noEmit",
            "--target",
            "es2024",
            "--module",
            "nodenext",
            "--skipLibCheck",
            "--pretty",
            "false",
        ])
        .arg(input)
        .output()
        .expect("run the verification package's TypeScript compiler")
}

const IMPORT: &str = "import type * as Wire from './workspace-governance.js';\n";

/// The phase-specific alias when Specta split the root, else the root itself.
fn phase_alias(declarations: &str, root: &str, phase: &str) -> String {
    let phased = format!("{root}{phase}");
    if declarations.contains(&format!("export type {phased} =")) {
        return phased;
    }
    assert!(
        declarations.contains(&format!("export type {root} =")),
        "missing {root}"
    );
    root.to_owned()
}

#[test]
fn rust_written_governance_wire_typechecks_in_both_typescript_phases() {
    let declarations = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/workspace-governance.ts"),
    )
    .unwrap();
    let mut assignments = String::from(IMPORT);
    for (root, value) in positive_specimens() {
        for phase in ["_Serialize", "_Deserialize"] {
            let alias = phase_alias(&declarations, root, phase);
            writeln!(assignments, "({value} satisfies Wire.{alias});").unwrap();
        }
    }
    let output = compile("positive.ts", &assignments);
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn refused_governance_forms_fail_typescript_at_each_specimen() {
    let declarations = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/workspace-governance.ts"),
    )
    .unwrap();
    let mut assignments = String::from(IMPORT);
    let mut expected_lines = Vec::new();
    for (root, value) in negative_specimens() {
        let alias = phase_alias(&declarations, root, "_Deserialize");
        expected_lines.push(assignments.lines().count() + 1);
        writeln!(assignments, "({value} satisfies Wire.{alias});").unwrap();
    }
    let output = compile("negative.ts", &assignments);
    let diagnostics = String::from_utf8_lossy(&output.stdout);
    let mut actual_lines: Vec<usize> = diagnostics
        .lines()
        .filter_map(|line| {
            line.split_once("negative.ts(")?
                .1
                .split_once(',')?
                .0
                .parse()
                .ok()
        })
        .collect();
    actual_lines.dedup();
    assert_eq!(
        actual_lines, expected_lines,
        "one rejection per specimen: {diagnostics}"
    );
}
