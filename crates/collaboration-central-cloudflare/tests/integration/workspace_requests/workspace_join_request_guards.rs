//! Ask-to-Join guards on the Workerd host's real Durable Object store
//! (`data-and-access-spec` DA-R3, DA-R7, DA-R11): the twin of the Tokio
//! host's cases. Withdrawal binds its requester before the 24-hour log, and
//! approval never reports a membership an exhausted generation could not give.
use super::support::{Fixture, id, text};
use super::workspace_governance_support::{
    BOB, ORG_MANAGER, OWNER, OrgRole, apply_exact, caller, create, execute_join, governance, join,
    op, person, rows,
};
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, MyJoinRequestRecord, WorkspaceJoinRequestOp as Op,
    WorkspaceJoinRequestRefusal as Refusal, WorkspaceJoinRequestReply as Reply,
};
use central_storage::{CorruptReason, SqlValue, StoreFailure};
use workspace_ids::{JoinRequestId, WorkspaceId};
use workspace_model::workspace_membership::WorkspaceRole;

const GOVERNANCE_ROWS: &str = "SELECT (SELECT group_concat(approval_id||':'||state||':'||updated_at) FROM durable_action_approvals),(SELECT COUNT(*) FROM workspace_governance_events),(SELECT COUNT(*) FROM workspace_members)";

fn ask(operation: u32, workspace: &WorkspaceId) -> Op {
    Op::RequestJoin {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        requested_role: WorkspaceRole::WorkspaceOperator,
        note: None,
    }
}

fn withdraw(operation: u32, request: &JoinRequestId) -> Op {
    Op::WithdrawJoinRequest {
        operation_id: op(operation),
        join_request_id: request.clone(),
    }
}

fn requested(reply: Reply) -> MyJoinRequestRecord {
    match reply {
        Reply::Requested { request } => request,
        other => panic!("request refused: {other:?}"),
    }
}

/// DA-R3/DA-R7: another person's request and a missing one answer the same
/// `joinRequestNotFound`, fresh and on the requester's retained operation,
/// writing nothing; the requester's own retry still replays its receipt.
#[tokio::test]
async fn withdrawal_binds_its_requester_before_any_retained_answer() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6401, "Guarded").await;
    let requester = caller(&runtime, ORG_MANAGER, OrgRole::Manager, false).await;
    let other = caller(&runtime, BOB, OrgRole::Manager, false).await;
    let request = requested(join(&runtime, &requester, ask(0x6402, &workspace)).await);
    let missing: JoinRequestId = id(0x6499);
    let not_found = Reply::Refused {
        reason: Refusal::JoinRequestNotFound {},
    };

    let before = rows(&runtime, GOVERNANCE_ROWS, vec![]).await;
    assert_eq!(
        join(&runtime, &other, withdraw(0x6403, &request.join_request_id)).await,
        not_found
    );
    assert_eq!(
        join(&runtime, &other, withdraw(0x6404, &missing)).await,
        not_found
    );
    assert_eq!(rows(&runtime, GOVERNANCE_ROWS, vec![]).await, before);

    let withdrawn = Reply::Withdrawn {
        join_request_id: request.join_request_id.clone(),
    };
    assert_eq!(
        join(
            &runtime,
            &requester,
            withdraw(0x6405, &request.join_request_id)
        )
        .await,
        withdrawn
    );
    let after = rows(&runtime, GOVERNANCE_ROWS, vec![]).await;
    // The requester's retained operation, reused by someone else on the same
    // request or on a missing one, is not a conflict they can observe.
    for target in [&request.join_request_id, &missing] {
        assert_eq!(
            join(&runtime, &other, withdraw(0x6405, target)).await,
            not_found
        );
    }
    assert_eq!(rows(&runtime, GOVERNANCE_ROWS, vec![]).await, after);
    // Legitimate historical replay: the same requester, same operation.
    assert_eq!(
        join(
            &runtime,
            &requester,
            withdraw(0x6405, &request.join_request_id)
        )
        .await,
        withdrawn
    );
    fixture.host.close().await;
}

/// DA-R11: approving a requester whose removed row is at the last safe
/// generation fails closed like a direct add, leaving the request pending
/// and the row exactly as stored.
#[tokio::test]
async fn approval_over_an_exhausted_generation_fails_closed() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6411, "Exhausted").await;
    let exhausted = "019f0000-0000-7000-8000-00000000a2f1";
    apply_exact(
        &runtime,
        "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES (?,?,?,'workspace_operator','removed',9007199254740991,'invite',?,'2030-03-17T17:10:00.000Z',?,'2030-03-17T17:10:00.000Z','2030-03-17T17:10:00.000Z')",
        vec![
            text(exhausted),
            text(&workspace),
            text(person(ORG_MANAGER)),
            text(person(OWNER)),
            text(person(OWNER)),
        ],
    )
    .await;
    let requester = caller(&runtime, ORG_MANAGER, OrgRole::Manager, false).await;
    let request = requested(join(&runtime, &requester, ask(0x6412, &workspace)).await);
    let approve = Op::DecideJoinRequest {
        operation_id: op(0x6413),
        workspace_id: workspace.clone(),
        join_request_id: request.join_request_id.clone(),
        decision: JoinRequestDecision::Approve,
    };
    assert_eq!(
        execute_join(&runtime, &owner, approve).await,
        Err(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "workspace_members.membership_generation".to_owned()
            }
        })
    );
    assert_eq!(
        rows(
            &runtime,
            "SELECT state,membership_generation,removed_at FROM workspace_members WHERE membership_id=?",
            vec![text(exhausted)],
        )
        .await,
        [[
            text("removed"),
            SqlValue::Integer(9_007_199_254_740_991.try_into().unwrap()),
            text("2030-03-17T17:10:00.000Z"),
        ]]
    );
    assert_eq!(
        rows(
            &runtime,
            "SELECT state FROM durable_action_approvals WHERE approval_id=?",
            vec![text(&request.join_request_id)],
        )
        .await,
        [[text("pending")]]
    );
    fixture.host.close().await;
}
