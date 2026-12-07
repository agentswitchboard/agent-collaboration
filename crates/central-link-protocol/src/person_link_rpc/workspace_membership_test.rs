use super::super::closed_wire_test_support::{
    CREATED_AT, MANAGER, MEMBERSHIP, OPERATION, OTHER_WORKSPACE, PERSON, UPDATED_AT, WORKSPACE,
    assert_closed_round_trip, assert_refused, parse,
};
use super::{
    MembershipCursor, WorkspaceMemberRecord, WorkspaceMembershipRefusal, WorkspaceMembershipReply,
    WorkspaceMembershipRequest,
};
use serde_json::{Value, json};
use std::num::NonZeroU32;
use workspace_model::workspace_membership::{MembershipAddedVia, MembershipState, WorkspaceRole};

fn member_record() -> (WorkspaceMemberRecord, Value) {
    (
        WorkspaceMemberRecord {
            membership_id: parse(MEMBERSHIP),
            workspace_id: parse(WORKSPACE),
            person_id: parse(PERSON),
            role: WorkspaceRole::WorkspaceOperator,
            state: MembershipState::Active,
            added_via: MembershipAddedVia::JoinRequestApproved,
            added_by_person_id: parse(MANAGER),
            created_at: CREATED_AT.parse().unwrap(),
            updated_at: UPDATED_AT.parse().unwrap(),
        },
        json!({
            "membershipId": MEMBERSHIP,
            "workspaceId": WORKSPACE,
            "personId": PERSON,
            "role": "workspaceOperator",
            "state": "active",
            "addedVia": "joinRequestApproved",
            "addedByPersonId": MANAGER,
            "createdAt": CREATED_AT,
            "updatedAt": UPDATED_AT,
        }),
    )
}

fn cursor() -> (MembershipCursor, Value) {
    (
        MembershipCursor {
            workspace_id: parse(WORKSPACE),
            membership_id: parse(MEMBERSHIP),
        },
        json!({"workspaceId": WORKSPACE, "membershipId": MEMBERSHIP}),
    )
}

/// Every request operation in its designed camelCase form.
#[test]
fn every_membership_request_has_its_closed_camel_case_wire() {
    let (after, after_wire) = cursor();
    let cases = [
        (
            WorkspaceMembershipRequest::AddMember {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                target_person_id: parse(PERSON),
                role: WorkspaceRole::WorkspaceManager,
            },
            json!({"operation": "addMember", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON, "role": "workspaceManager"}),
        ),
        (
            WorkspaceMembershipRequest::UpdateMemberRole {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                target_person_id: parse(PERSON),
                role: WorkspaceRole::WorkspaceOperator,
            },
            json!({"operation": "updateMemberRole", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON, "role": "workspaceOperator"}),
        ),
        (
            WorkspaceMembershipRequest::RemoveMember {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                target_person_id: parse(PERSON),
            },
            json!({"operation": "removeMember", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON}),
        ),
        (
            WorkspaceMembershipRequest::LeaveWorkspace {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
            },
            json!({"operation": "leaveWorkspace", "operationId": OPERATION, "workspaceId": WORKSPACE}),
        ),
        (
            WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
            },
            json!({"operation": "joinWorkspaceAsOwner", "operationId": OPERATION, "workspaceId": WORKSPACE}),
        ),
        (
            WorkspaceMembershipRequest::ListMembers {
                workspace_id: parse(WORKSPACE),
                after: Some(after),
                limit: 2.try_into().unwrap(),
            },
            json!({"operation": "listMembers", "workspaceId": WORKSPACE, "after": after_wire, "limit": 2}),
        ),
        (
            WorkspaceMembershipRequest::ListMembers {
                workspace_id: parse(WORKSPACE),
                after: None,
                limit: 100.try_into().unwrap(),
            },
            json!({"operation": "listMembers", "workspaceId": WORKSPACE, "after": null, "limit": 100}),
        ),
    ];
    for (request, wire) in &cases {
        assert_closed_round_trip(request, wire);
    }
}

#[test]
fn membership_requests_refuse_open_or_ambiguous_forms() {
    for wire in [
        // The cursor is present even when null, and limits stay within 1..=100.
        json!({"operation": "listMembers", "workspaceId": WORKSPACE, "limit": 2}),
        json!({"operation": "listMembers", "workspaceId": WORKSPACE, "after": null, "limit": 0}),
        json!({"operation": "listMembers", "workspaceId": WORKSPACE, "after": null, "limit": 101}),
        // A remove names its target; a leave never does.
        json!({"operation": "removeMember", "operationId": OPERATION, "workspaceId": WORKSPACE}),
        json!({"operation": "leaveWorkspace", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON}),
        // Stored spellings, unknown operations and the array form stay out.
        json!({"operation": "addMember", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON, "role": "workspace_manager"}),
        json!({"operation": "add_member", "operationId": OPERATION, "workspaceId": WORKSPACE, "targetPersonId": PERSON, "role": "workspaceManager"}),
        json!({"operation": "promote", "operationId": OPERATION, "workspaceId": WORKSPACE}),
        json!(["leaveWorkspace", OPERATION, WORKSPACE]),
    ] {
        assert_refused::<WorkspaceMembershipRequest>(&wire);
    }
}

/// Each reply names which operation it answers; `removed` and `left` stay distinct.
#[test]
fn every_membership_reply_has_its_closed_camel_case_wire() {
    let (record, record_wire) = member_record();
    let (next, next_wire) = cursor();
    let cases = [
        (
            WorkspaceMembershipReply::Member {
                membership: record.clone(),
            },
            json!({"result": "member", "membership": record_wire}),
        ),
        (
            WorkspaceMembershipReply::Removed {
                workspace_id: parse(WORKSPACE),
                person_id: parse(PERSON),
            },
            json!({"result": "removed", "workspaceId": WORKSPACE, "personId": PERSON}),
        ),
        (
            WorkspaceMembershipReply::Left {
                workspace_id: parse(WORKSPACE),
                person_id: parse(PERSON),
            },
            json!({"result": "left", "workspaceId": WORKSPACE, "personId": PERSON}),
        ),
        (
            WorkspaceMembershipReply::MembersPage {
                members: vec![record],
                next: Some(next),
            },
            json!({"result": "membersPage", "members": [record_wire], "next": next_wire}),
        ),
        (
            WorkspaceMembershipReply::MembersPage {
                members: vec![],
                next: None,
            },
            json!({"result": "membersPage", "members": [], "next": null}),
        ),
        (
            WorkspaceMembershipReply::Refused {
                reason: WorkspaceMembershipRefusal::NotMember {},
            },
            json!({"result": "refused", "reason": {"kind": "notMember"}}),
        ),
    ];
    for (reply, wire) in &cases {
        assert_closed_round_trip(reply, wire);
    }
    assert_refused::<WorkspaceMembershipReply>(&json!({"result": "membersPage", "members": []}));
}

#[test]
fn every_membership_refusal_has_its_closed_camel_case_wire() {
    use WorkspaceMembershipRefusal as Refusal;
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
        (
            Refusal::WorkspaceArchived {},
            json!({"kind": "workspaceArchived"}),
        ),
        (Refusal::NotMember {}, json!({"kind": "notMember"})),
        (
            Refusal::NotWorkspaceManager {},
            json!({"kind": "notWorkspaceManager"}),
        ),
        (
            Refusal::LastWorkspaceManager {},
            json!({"kind": "lastWorkspaceManager"}),
        ),
        (
            Refusal::TargetPersonInactive {},
            json!({"kind": "targetPersonInactive"}),
        ),
        (
            Refusal::TargetNotMember {},
            json!({"kind": "targetNotMember"}),
        ),
        (Refusal::AlreadyMember {}, json!({"kind": "alreadyMember"})),
        (Refusal::InvalidCursor {}, json!({"kind": "invalidCursor"})),
        (
            Refusal::OperationConflict {},
            json!({"kind": "operationConflict"}),
        ),
    ];
    for (refusal, wire) in &cases {
        assert_closed_round_trip(refusal, wire);
    }
    assert_refused::<Refusal>(&json!({"kind": "secondFactorRequired", "withinSeconds": 0}));
    assert_refused::<Refusal>(&json!({"kind": "secondFactorRequired"}));
}

#[test]
fn member_records_and_cursors_refuse_the_internal_generation_and_array_forms() {
    let (_, mut record_wire) = member_record();
    record_wire["membershipGeneration"] = json!(1);
    assert_refused::<WorkspaceMemberRecord>(&record_wire);
    assert_refused::<MembershipCursor>(&json!([WORKSPACE, MEMBERSHIP]));
    assert_refused::<MembershipCursor>(&json!({"workspaceId": OTHER_WORKSPACE}));
}

/// Any membership request built from arbitrary ids, roles and limits writes a
/// closed wire that reads back to itself.
#[hegel::test(test_cases = 200)]
fn generated_membership_requests_round_trip(case: hegel::TestCase) {
    use hegel::generators as gs;
    let id = |case: &hegel::TestCase, kind: u8| {
        let suffix = case.draw(gs::integers::<u64>().max_value(0xffff_ffff_ffff));
        format!(
            "01890f2e-7b4c-7cc0-98c4-{kind:02x}{:010x}",
            suffix & 0xff_ffff_ffff
        )
    };
    let role = case.draw(gs::sampled_from(WorkspaceRole::ALL.to_vec()));
    let operation_id = parse(&id(&case, 1));
    let workspace_id = parse(&id(&case, 2));
    let target_person_id = parse(&id(&case, 3));
    let request = match case.draw(gs::integers::<u8>().max_value(5)) {
        0 => WorkspaceMembershipRequest::AddMember {
            operation_id,
            workspace_id,
            target_person_id,
            role,
        },
        1 => WorkspaceMembershipRequest::UpdateMemberRole {
            operation_id,
            workspace_id,
            target_person_id,
            role,
        },
        2 => WorkspaceMembershipRequest::RemoveMember {
            operation_id,
            workspace_id,
            target_person_id,
        },
        3 => WorkspaceMembershipRequest::LeaveWorkspace {
            operation_id,
            workspace_id,
        },
        4 => WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
            operation_id,
            workspace_id,
        },
        _ => WorkspaceMembershipRequest::ListMembers {
            after: case.draw(gs::booleans()).then(|| MembershipCursor {
                workspace_id: workspace_id.clone(),
                membership_id: parse(&id(&case, 4)),
            }),
            workspace_id,
            limit: case
                .draw(gs::integers::<u16>().min_value(1).max_value(100))
                .try_into()
                .unwrap(),
        },
    };
    let wire = serde_json::to_value(&request).unwrap();
    assert_eq!(
        serde_json::from_value::<WorkspaceMembershipRequest>(wire.clone()).unwrap(),
        request
    );
    assert!(!wire.to_string().contains('_'), "{wire}");
}
