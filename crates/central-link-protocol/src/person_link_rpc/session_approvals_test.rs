use super::super::closed_wire_test_support::{
    CREATED_AT, EXPIRES_AT, MANAGER, OPERATION, PERSON, UPDATED_AT, WORKSPACE,
    assert_closed_round_trip, assert_refused, parse,
};
use super::{
    FullAccessTargetText, JoinRequestDecision, PersonSessionApprovalOp,
    PersonSessionApprovalRefusal, PersonSessionApprovalReply, SessionActionApprovalRecord,
    SessionApprovalCursor, SessionApprovalKind, SessionApprovalSubject, SessionFullAccessTarget,
};
use crate::session_action_approval_rpc::{
    SessionActionApprovalOp, SessionActionApprovalRefusal, SessionActionApprovalReply,
};
use fleet_identity_protocol::HarnessKind;
use serde_json::{Value, json};
use std::num::NonZeroU32;
use workspace_model::workspace_membership::{JoinRequestResolution, JoinRequestState};

const APPROVAL: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f1";
const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f2";
const ENROLLMENT: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f3";
const CENTRAL_SESSION: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f4";

fn elevate_target() -> (SessionFullAccessTarget, Value) {
    (
        SessionFullAccessTarget::ElevateSession {
            central_session_id: parse(CENTRAL_SESSION),
            agent_session_id: parse("agent-chat-1"),
            mode: parse("bypassPermissions"),
        },
        json!({
            "kind": "elevateSession",
            "centralSessionId": CENTRAL_SESSION,
            "agentSessionId": "agent-chat-1",
            "mode": "bypassPermissions",
        }),
    )
}

fn admission_record() -> (SessionActionApprovalRecord, Value) {
    (
        SessionActionApprovalRecord {
            approval_id: parse(APPROVAL),
            workspace_id: parse(WORKSPACE),
            workspace_name: "Design".to_owned().try_into().unwrap(),
            machine_id: parse(MACHINE),
            enrollment_id: parse(ENROLLMENT),
            owner_person_id: parse(PERSON),
            subject: SessionApprovalSubject::SessionAdmission {
                agent_session_id: parse("agent-chat-1"),
                harness: HarnessKind::Claude,
            },
            state: JoinRequestState::Approved,
            resolution_reason: Some(JoinRequestResolution::ManagerApproved),
            decided_by_person_id: Some(parse(PERSON)),
            decided_at: Some(UPDATED_AT.parse().unwrap()),
            consumed_at: None,
            expires_at: EXPIRES_AT.parse().unwrap(),
            created_at: CREATED_AT.parse().unwrap(),
            updated_at: UPDATED_AT.parse().unwrap(),
        },
        json!({
            "approvalId": APPROVAL,
            "workspaceId": WORKSPACE,
            "workspaceName": "Design",
            "machineId": MACHINE,
            "enrollmentId": ENROLLMENT,
            "ownerPersonId": PERSON,
            "subject": {
                "kind": "sessionAdmission",
                "agentSessionId": "agent-chat-1",
                "harness": "claude",
            },
            "state": "approved",
            "resolutionReason": "managerApproved",
            "decidedByPersonId": PERSON,
            "decidedAt": UPDATED_AT,
            "consumedAt": null,
            "expiresAt": EXPIRES_AT,
            "createdAt": CREATED_AT,
            "updatedAt": UPDATED_AT,
        }),
    )
}

#[test]
fn every_person_session_approval_message_has_its_closed_camel_case_wire() {
    let (record, record_wire) = admission_record();
    let read = PersonSessionApprovalOp::ReadSessionApproval {
        approval_id: parse(APPROVAL),
    };
    assert!(read.is_read());
    assert_closed_round_trip(
        &read,
        &json!({"operation":"readSessionApproval","approvalId":APPROVAL}),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Approval {
            approval: Box::new(record.clone()),
        },
        &json!({"result":"approval","approval":record_wire}),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Withdrawn {
            approval_id: parse(APPROVAL),
        },
        &json!({"result":"withdrawn","approvalId":APPROVAL}),
    );
    let cursor = SessionApprovalCursor {
        owner_person_id: parse(PERSON),
        approval_id: parse(APPROVAL),
    };
    let cursor_wire = json!({ "ownerPersonId": PERSON, "approvalId": APPROVAL });
    let operation = PersonSessionApprovalOp::ListMyMachineSessionApprovals {
        workspace_id: Some(parse(WORKSPACE)),
        kind: Some(SessionApprovalKind::SessionFullAccess),
        after: Some(cursor.clone()),
        limit: serde_json::from_value(json!(25)).unwrap(),
    };
    assert!(operation.is_read());
    assert_closed_round_trip(
        &operation,
        &json!({
            "operation": "listMyMachineSessionApprovals",
            "workspaceId": WORKSPACE,
            "kind": "sessionFullAccess",
            "after": cursor_wire,
            "limit": 25,
        }),
    );
    let operation = PersonSessionApprovalOp::DecideSessionApproval {
        operation_id: parse(OPERATION),
        approval_id: parse(APPROVAL),
        decision: JoinRequestDecision::Approve,
    };
    assert!(!operation.is_read());
    assert_closed_round_trip(
        &operation,
        &json!({
            "operation": "decideSessionApproval",
            "operationId": OPERATION,
            "approvalId": APPROVAL,
            "decision": "approve",
        }),
    );
    let operation = PersonSessionApprovalOp::WithdrawSessionApproval {
        operation_id: parse(OPERATION),
        approval_id: parse(APPROVAL),
    };
    assert!(!operation.is_read());
    assert_closed_round_trip(
        &operation,
        &json!({
            "operation": "withdrawSessionApproval",
            "operationId": OPERATION,
            "approvalId": APPROVAL,
        }),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Page {
            approvals: vec![record.clone()],
            next: Some(cursor),
        },
        &json!({ "result": "page", "approvals": [record_wire], "next": cursor_wire }),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Decided {
            approval: Box::new(record),
        },
        &json!({ "result": "decided", "approval": record_wire }),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Refused {
            reason: PersonSessionApprovalRefusal::SecondFactorRequired {
                within_seconds: NonZeroU32::new(900).unwrap(),
            },
        },
        &json!({
            "result": "refused",
            "reason": { "kind": "secondFactorRequired", "withinSeconds": 900 },
        }),
    );
    assert_closed_round_trip(
        &PersonSessionApprovalReply::Refused {
            reason: PersonSessionApprovalRefusal::NotMachineOwner {},
        },
        &json!({ "result": "refused", "reason": { "kind": "notMachineOwner" } }),
    );
}

#[test]
fn every_machine_session_approval_message_has_its_closed_camel_case_wire() {
    let (target, target_wire) = elevate_target();
    let (record, record_wire) = admission_record();
    assert_closed_round_trip(
        &SessionActionApprovalOp::RequestSessionAdmission {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            agent_session_id: parse("agent-chat-1"),
            harness: HarnessKind::Codex,
        },
        &json!({
            "operation": "requestSessionAdmission",
            "operationId": OPERATION,
            "workspaceId": WORKSPACE,
            "agentSessionId": "agent-chat-1",
            "harness": "codex",
        }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalOp::RequestSessionFullAccess {
            operation_id: parse(OPERATION),
            workspace_id: parse(WORKSPACE),
            target: target.clone(),
            requested_by_session_id: None,
            note: Some(parse("ship the release")),
        },
        &json!({
            "operation": "requestSessionFullAccess",
            "operationId": OPERATION,
            "workspaceId": WORKSPACE,
            "target": target_wire,
            "requestedBySessionId": null,
            "note": "ship the release",
        }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalOp::CheckSessionActionApproval {
            approval_id: parse(APPROVAL),
        },
        &json!({ "operation": "checkSessionActionApproval", "approvalId": APPROVAL }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalOp::ConsumeSessionFullAccess {
            operation_id: parse(OPERATION),
            approval_id: parse(APPROVAL),
            workspace_id: parse(WORKSPACE),
            target,
        },
        &json!({
            "operation": "consumeSessionFullAccess",
            "operationId": OPERATION,
            "approvalId": APPROVAL,
            "workspaceId": WORKSPACE,
            "target": target_wire,
        }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalReply::Pending {
            approval: Box::new(record),
        },
        &json!({ "result": "pending", "approval": record_wire }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalReply::Consumed {
            approval_id: parse(APPROVAL),
            approved_by_person_id: parse(MANAGER),
            consumed_at: UPDATED_AT.parse().unwrap(),
        },
        &json!({
            "result": "consumed",
            "approvalId": APPROVAL,
            "approvedByPersonId": MANAGER,
            "consumedAt": UPDATED_AT,
        }),
    );
    assert_closed_round_trip(
        &SessionActionApprovalReply::Refused {
            reason: SessionActionApprovalRefusal::ApprovalTargetMismatch {},
        },
        &json!({ "result": "refused", "reason": { "kind": "approvalTargetMismatch" } }),
    );
}

/// A record whose outcome fields disagree, or that was used without being
/// approved, never decodes; required-null fields must be present.
#[test]
fn inconsistent_session_approval_records_are_refused() {
    let (_, wire) = admission_record();
    for (field, value) in [
        ("state", json!("pending")),
        ("decidedByPersonId", json!(null)),
        ("resolutionReason", json!("expired")),
    ] {
        let mut damaged = wire.clone();
        damaged[field] = value;
        assert_refused::<SessionActionApprovalRecord>(&damaged);
    }
    let mut used_declined = wire.clone();
    used_declined["state"] = json!("declined");
    used_declined["resolutionReason"] = json!("managerDeclined");
    used_declined["consumedAt"] = json!(UPDATED_AT);
    assert_refused::<SessionActionApprovalRecord>(&used_declined);
    let mut missing = wire;
    missing.as_object_mut().unwrap().remove("consumedAt");
    assert_refused::<SessionActionApprovalRecord>(&missing);
}

#[test]
fn full_access_target_text_is_bounded_and_printable() {
    for accepted in ["bypassPermissions", "a", &"m".repeat(128)] {
        assert!(FullAccessTargetText::try_from(accepted.to_owned()).is_ok());
    }
    for refused in ["", "   ", "line\nbreak", &"m".repeat(129)] {
        assert!(FullAccessTargetText::try_from(refused.to_owned()).is_err());
        assert_refused::<FullAccessTargetText>(&json!(refused));
    }
}

#[test]
fn a_subject_names_its_kind() {
    let (record, _) = admission_record();
    assert_eq!(record.kind(), SessionApprovalKind::SessionAdmission);
    let (target, _) = elevate_target();
    let full_access = SessionApprovalSubject::SessionFullAccess {
        target,
        requested_by_session_id: None,
        note: None,
    };
    assert_eq!(full_access.kind(), SessionApprovalKind::SessionFullAccess);
}
