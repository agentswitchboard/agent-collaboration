use super::super::closed_wire_test_support::{
    CREATED_AT, EXPIRES_AT, JOIN_REQUEST, MANAGER, MEMBERSHIP, OPERATION, PERSON, UPDATED_AT,
    WORKSPACE, assert_closed_round_trip, assert_refused, parse,
};
use super::{
    JoinRequestDecision, MyJoinRequestCursor, MyJoinRequestRecord, WorkspaceJoinRequestCursor,
    WorkspaceJoinRequestOp, WorkspaceJoinRequestRecord, WorkspaceJoinRequestRefusal,
    WorkspaceJoinRequestReply,
};
use crate::person_link_rpc::WorkspaceMemberRecord;
use serde_json::{Value, json};
use std::num::NonZeroU32;
use workspace_model::workspace_membership::{
    JoinRequestResolution, JoinRequestState, MembershipAddedVia, MembershipState, WorkspaceRole,
};

fn my_request() -> (MyJoinRequestRecord, Value) {
    (
        MyJoinRequestRecord {
            join_request_id: parse(JOIN_REQUEST),
            workspace_id: parse(WORKSPACE),
            requested_role: WorkspaceRole::WorkspaceOperator,
            note: Some(parse("I run the release machines")),
            state: JoinRequestState::Pending,
            resolution_reason: None,
            expires_at: EXPIRES_AT.parse().unwrap(),
            created_at: CREATED_AT.parse().unwrap(),
            updated_at: CREATED_AT.parse().unwrap(),
        },
        json!({
            "joinRequestId": JOIN_REQUEST,
            "workspaceId": WORKSPACE,
            "requestedRole": "workspaceOperator",
            "note": "I run the release machines",
            "state": "pending",
            "resolutionReason": null,
            "expiresAt": EXPIRES_AT,
            "createdAt": CREATED_AT,
            "updatedAt": CREATED_AT,
        }),
    )
}

fn decided_request() -> (WorkspaceJoinRequestRecord, Value) {
    (
        WorkspaceJoinRequestRecord {
            join_request_id: parse(JOIN_REQUEST),
            workspace_id: parse(WORKSPACE),
            requester_person_id: parse(PERSON),
            requested_role: WorkspaceRole::WorkspaceOperator,
            note: None,
            state: JoinRequestState::Approved,
            resolution_reason: Some(JoinRequestResolution::ManagerApproved),
            decided_by_person_id: Some(parse(MANAGER)),
            decided_at: Some(UPDATED_AT.parse().unwrap()),
            expires_at: EXPIRES_AT.parse().unwrap(),
            created_at: CREATED_AT.parse().unwrap(),
            updated_at: UPDATED_AT.parse().unwrap(),
        },
        json!({
            "joinRequestId": JOIN_REQUEST,
            "workspaceId": WORKSPACE,
            "requesterPersonId": PERSON,
            "requestedRole": "workspaceOperator",
            "note": null,
            "state": "approved",
            "resolutionReason": "managerApproved",
            "decidedByPersonId": MANAGER,
            "decidedAt": UPDATED_AT,
            "expiresAt": EXPIRES_AT,
            "createdAt": CREATED_AT,
            "updatedAt": UPDATED_AT,
        }),
    )
}

#[test]
fn every_join_request_operation_has_its_closed_camel_case_wire() {
    let mine = MyJoinRequestCursor {
        requester_person_id: parse(PERSON),
        join_request_id: parse(JOIN_REQUEST),
    };
    let theirs = WorkspaceJoinRequestCursor {
        workspace_id: parse(WORKSPACE),
        join_request_id: parse(JOIN_REQUEST),
    };
    let cases = [
        (
            WorkspaceJoinRequestOp::RequestJoin {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                requested_role: WorkspaceRole::WorkspaceManager,
                note: None,
            },
            json!({"operation": "requestJoin", "operationId": OPERATION, "workspaceId": WORKSPACE, "requestedRole": "workspaceManager", "note": null}),
        ),
        (
            WorkspaceJoinRequestOp::WithdrawJoinRequest {
                operation_id: parse(OPERATION),
                join_request_id: parse(JOIN_REQUEST),
            },
            json!({"operation": "withdrawJoinRequest", "operationId": OPERATION, "joinRequestId": JOIN_REQUEST}),
        ),
        (
            WorkspaceJoinRequestOp::ListMyJoinRequests {
                after: Some(mine),
                limit: 10.try_into().unwrap(),
            },
            json!({"operation": "listMyJoinRequests", "after": {"requesterPersonId": PERSON, "joinRequestId": JOIN_REQUEST}, "limit": 10}),
        ),
        (
            WorkspaceJoinRequestOp::ListWorkspaceJoinRequests {
                workspace_id: parse(WORKSPACE),
                after: Some(theirs),
                limit: 100.try_into().unwrap(),
            },
            json!({"operation": "listWorkspaceJoinRequests", "workspaceId": WORKSPACE, "after": {"workspaceId": WORKSPACE, "joinRequestId": JOIN_REQUEST}, "limit": 100}),
        ),
        (
            WorkspaceJoinRequestOp::DecideJoinRequest {
                operation_id: parse(OPERATION),
                workspace_id: parse(WORKSPACE),
                join_request_id: parse(JOIN_REQUEST),
                decision: JoinRequestDecision::Decline,
            },
            json!({"operation": "decideJoinRequest", "operationId": OPERATION, "workspaceId": WORKSPACE, "joinRequestId": JOIN_REQUEST, "decision": "decline"}),
        ),
    ];
    for (operation, wire) in &cases {
        assert_closed_round_trip(operation, wire);
    }
    for wire in [
        json!({"operation": "requestJoin", "operationId": OPERATION, "workspaceId": WORKSPACE, "requestedRole": "workspaceManager"}),
        json!({"operation": "requestJoin", "operationId": OPERATION, "workspaceId": WORKSPACE, "requestedRole": "workspaceManager", "note": ""}),
        json!({"operation": "requestJoin", "operationId": OPERATION, "workspaceId": WORKSPACE, "requestedRole": "workspaceManager", "note": "x".repeat(501)}),
        json!({"operation": "decideJoinRequest", "operationId": OPERATION, "workspaceId": WORKSPACE, "joinRequestId": JOIN_REQUEST, "decision": "approved"}),
        json!({"operation": "listMyJoinRequests", "after": null, "limit": 0}),
    ] {
        assert_refused::<WorkspaceJoinRequestOp>(&wire);
    }
}

/// The requester's projection never carries the deciding manager.
#[test]
fn the_requesters_record_omits_the_decider() {
    let (mine, mut wire) = my_request();
    assert_closed_round_trip(&mine, &wire);
    wire["decidedByPersonId"] = json!(MANAGER);
    assert_refused::<MyJoinRequestRecord>(&wire);
}

/// A record whose state, reason and decision metadata disagree is refused.
#[test]
fn join_request_records_refuse_inconsistent_outcomes() {
    let (_, mine) = my_request();
    let mut resolved_while_pending = mine.clone();
    resolved_while_pending["resolutionReason"] = json!("expired");
    assert_refused::<MyJoinRequestRecord>(&resolved_while_pending);
    let mut expired_without_reason = mine;
    expired_without_reason["state"] = json!("expired");
    assert_refused::<MyJoinRequestRecord>(&expired_without_reason);

    let (record, decided) = decided_request();
    assert_closed_round_trip(&record, &decided);
    let mut undecided_approval = decided.clone();
    undecided_approval["decidedByPersonId"] = Value::Null;
    assert_refused::<WorkspaceJoinRequestRecord>(&undecided_approval);
    let mut withdrawn_with_decider = decided.clone();
    withdrawn_with_decider["state"] = json!("withdrawn");
    withdrawn_with_decider["resolutionReason"] = json!("requesterWithdrew");
    assert_refused::<WorkspaceJoinRequestRecord>(&withdrawn_with_decider);
    let mut superseded_by_archive = decided;
    superseded_by_archive["state"] = json!("superseded");
    superseded_by_archive["resolutionReason"] = json!("workspaceArchived");
    superseded_by_archive["decidedByPersonId"] = Value::Null;
    let archived: WorkspaceJoinRequestRecord =
        serde_json::from_value(superseded_by_archive).unwrap();
    assert_eq!(archived.state, JoinRequestState::Superseded);
}

#[test]
fn every_join_request_reply_has_its_closed_camel_case_wire() {
    let (mine, mine_wire) = my_request();
    let (record, record_wire) = decided_request();
    let membership = WorkspaceMemberRecord {
        membership_id: parse(MEMBERSHIP),
        workspace_id: parse(WORKSPACE),
        person_id: parse(PERSON),
        role: WorkspaceRole::WorkspaceOperator,
        state: MembershipState::Active,
        added_via: MembershipAddedVia::JoinRequestApproved,
        added_by_person_id: parse(MANAGER),
        created_at: UPDATED_AT.parse().unwrap(),
        updated_at: UPDATED_AT.parse().unwrap(),
    };
    let membership_wire = serde_json::to_value(&membership).unwrap();
    let cases = [
        (
            WorkspaceJoinRequestReply::Requested {
                request: mine.clone(),
            },
            json!({"result": "requested", "request": mine_wire}),
        ),
        (
            WorkspaceJoinRequestReply::Withdrawn {
                join_request_id: parse(JOIN_REQUEST),
            },
            json!({"result": "withdrawn", "joinRequestId": JOIN_REQUEST}),
        ),
        (
            WorkspaceJoinRequestReply::Decided {
                request: record.clone(),
                membership: Some(membership),
            },
            json!({"result": "decided", "request": record_wire, "membership": membership_wire}),
        ),
        (
            WorkspaceJoinRequestReply::MyRequestsPage {
                requests: vec![mine],
                next: None,
            },
            json!({"result": "myRequestsPage", "requests": [mine_wire], "next": null}),
        ),
        (
            WorkspaceJoinRequestReply::WorkspaceRequestsPage {
                requests: vec![record],
                next: Some(WorkspaceJoinRequestCursor {
                    workspace_id: parse(WORKSPACE),
                    join_request_id: parse(JOIN_REQUEST),
                }),
            },
            json!({"result": "workspaceRequestsPage", "requests": [record_wire], "next": {"workspaceId": WORKSPACE, "joinRequestId": JOIN_REQUEST}}),
        ),
        (
            WorkspaceJoinRequestReply::Refused {
                reason: WorkspaceJoinRequestRefusal::PendingRequestExists {},
            },
            json!({"result": "refused", "reason": {"kind": "pendingRequestExists"}}),
        ),
    ];
    for (reply, wire) in &cases {
        assert_closed_round_trip(reply, wire);
    }
}

#[test]
fn every_join_request_refusal_has_its_closed_camel_case_wire() {
    use WorkspaceJoinRequestRefusal as Refusal;
    let cases = [
        (Refusal::NotPermitted {}, json!({"kind": "notPermitted"})),
        (
            Refusal::SecondFactorRequired {
                within_seconds: NonZeroU32::new(900).unwrap(),
            },
            json!({"kind": "secondFactorRequired", "withinSeconds": 900}),
        ),
        (Refusal::NotMember {}, json!({"kind": "notMember"})),
        (
            Refusal::NotWorkspaceManager {},
            json!({"kind": "notWorkspaceManager"}),
        ),
        (
            Refusal::WorkspaceNotFound {},
            json!({"kind": "workspaceNotFound"}),
        ),
        (
            Refusal::WorkspaceArchived {},
            json!({"kind": "workspaceArchived"}),
        ),
        (Refusal::AlreadyMember {}, json!({"kind": "alreadyMember"})),
        (
            Refusal::PendingRequestExists {},
            json!({"kind": "pendingRequestExists"}),
        ),
        (
            Refusal::JoinRequestNotFound {},
            json!({"kind": "joinRequestNotFound"}),
        ),
        (
            Refusal::JoinRequestAlreadyTerminal {},
            json!({"kind": "joinRequestAlreadyTerminal"}),
        ),
        (Refusal::InvalidCursor {}, json!({"kind": "invalidCursor"})),
        (
            Refusal::OperationConflict {},
            json!({"kind": "operationConflict"}),
        ),
    ];
    for (refusal, wire) in &cases {
        assert_closed_round_trip(refusal, wire);
    }
}
