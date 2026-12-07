//! Ask-to-Join on the Workerd host's real Durable Object store
//! (`data-and-access-spec` DA-R3, DA-R7, check DA-V2): the twin of the Tokio
//! host's cases. Requests live in the durable action approval envelope and
//! never in the live agent approval tables.
use super::support::{Fixture, text};
use super::workspace_governance_support::{
    ALICE, BOB, GovernanceCaller, ORG_MANAGER, OWNER, OrgRole, Runtime, advance, caller, create,
    governance, join, membership, op, org_settings, person, roster, rows, set_person_floor,
};
use central_link_protocol::person_link_rpc::{
    FieldPatch, JoinRequestDecision, MyJoinRequestCursor, MyJoinRequestRecord,
    OrgWorkspaceTargetState, UpdateOrgWorkspaceSettings, WorkspaceJoinRequestCursor,
    WorkspaceJoinRequestOp as Op, WorkspaceJoinRequestRefusal as Refusal,
    WorkspaceJoinRequestReply as Reply, WorkspaceMembershipRequest,
};
use central_storage::SqlValue;
use workspace_ids::{JoinRequestId, WorkspaceId};
use workspace_model::workspace_membership::{
    JoinRequestResolution, JoinRequestState, MembershipAddedVia, WorkspaceRole,
};

const OPERATOR: WorkspaceRole = WorkspaceRole::WorkspaceOperator;
const STORED_REQUEST: &str = "SELECT kind,workspace_id,requester_person_id,state,resolution_reason,decided_by_person_id FROM durable_action_approvals WHERE approval_id=?";

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

fn ask(operation: u32, workspace: &WorkspaceId) -> Op {
    Op::RequestJoin {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        requested_role: OPERATOR,
        note: Some("release duty".to_owned().try_into().unwrap()),
    }
}

fn decide(
    operation: u32,
    workspace: &WorkspaceId,
    request: &JoinRequestId,
    decision: JoinRequestDecision,
) -> Op {
    Op::DecideJoinRequest {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        join_request_id: request.clone(),
        decision,
    }
}

fn requested(reply: Reply) -> MyJoinRequestRecord {
    match reply {
        Reply::Requested { request } => request,
        other => panic!("request refused: {other:?}"),
    }
}

async fn my_requests(runtime: &Runtime, caller: &GovernanceCaller) -> Vec<MyJoinRequestRecord> {
    let list = Op::ListMyJoinRequests {
        after: None,
        limit: 100.try_into().unwrap(),
    };
    match join(runtime, caller, list).await {
        Reply::MyRequestsPage {
            requests,
            next: None,
        } => requests,
        other => panic!("list refused: {other:?}"),
    }
}

/// The stored envelope row of one request: kind, workspace, requester,
/// state, resolution and decider, as stored codes.
async fn stored_request(runtime: &Runtime, request: &JoinRequestId) -> Vec<Vec<SqlValue>> {
    rows(runtime, STORED_REQUEST, vec![text(request)]).await
}

/// DA-R3: a discoverer asks, managers list and decide, approval enrolls at
/// the requested role, and the requester's own view never names the decider.
#[tokio::test]
async fn a_requested_join_is_listed_decided_and_enrolls_the_requester() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6001, "Joinable").await;
    let manager = caller(&runtime, ORG_MANAGER, OrgRole::Manager, false).await;
    let bob = caller(&runtime, BOB, OrgRole::Member, true).await;
    assert_eq!(
        join(&runtime, &bob, ask(0x6002, &workspace)).await,
        refused(Refusal::NotPermitted {})
    );
    let request = requested(join(&runtime, &manager, ask(0x6003, &workspace)).await);
    assert_eq!(request.state, JoinRequestState::Pending);
    assert_eq!(
        stored_request(&runtime, &request.join_request_id).await,
        [[
            text("workspace_join"),
            text(&workspace),
            text(person(ORG_MANAGER)),
            text("pending"),
            SqlValue::Null,
            SqlValue::Null,
        ]]
    );
    assert_eq!(
        join(&runtime, &manager, ask(0x6004, &workspace)).await,
        refused(Refusal::PendingRequestExists {})
    );
    assert_eq!(
        my_requests(&runtime, &manager).await,
        std::slice::from_ref(&request)
    );

    // Only an active Workspace Manager lists the workspace's requests, and
    // each cursor must name its own scope.
    let listed = |after| Op::ListWorkspaceJoinRequests {
        workspace_id: workspace.clone(),
        after,
        limit: 10.try_into().unwrap(),
    };
    assert_eq!(
        join(&runtime, &bob, listed(None)).await,
        refused(Refusal::NotMember {})
    );
    membership(
        &runtime,
        &owner,
        WorkspaceMembershipRequest::AddMember {
            operation_id: op(0x6005),
            workspace_id: workspace.clone(),
            target_person_id: person(ALICE),
            role: OPERATOR,
        },
    )
    .await;
    let alice = caller(&runtime, ALICE, OrgRole::Member, true).await;
    assert_eq!(
        join(&runtime, &alice, listed(None)).await,
        refused(Refusal::NotWorkspaceManager {})
    );
    let Reply::WorkspaceRequestsPage { requests, .. } = join(&runtime, &owner, listed(None)).await
    else {
        panic!("manager list refused");
    };
    assert_eq!(requests[0].requester_person_id, person(ORG_MANAGER));
    let foreign: WorkspaceId = super::support::id(0x6099);
    assert_eq!(
        join(
            &runtime,
            &owner,
            listed(Some(WorkspaceJoinRequestCursor {
                workspace_id: foreign,
                join_request_id: request.join_request_id.clone()
            }))
        )
        .await,
        refused(Refusal::InvalidCursor {})
    );
    assert_eq!(
        join(
            &runtime,
            &manager,
            Op::ListMyJoinRequests {
                after: Some(MyJoinRequestCursor {
                    requester_person_id: person(OWNER),
                    join_request_id: request.join_request_id.clone()
                }),
                limit: 10.try_into().unwrap(),
            }
        )
        .await,
        refused(Refusal::InvalidCursor {})
    );
    // Deciding needs a fresh second factor.
    let stale_owner = caller(&runtime, OWNER, OrgRole::Owner, false).await;
    assert!(matches!(
        join(
            &runtime,
            &stale_owner,
            decide(
                0x6006,
                &workspace,
                &request.join_request_id,
                JoinRequestDecision::Approve
            )
        )
        .await,
        Reply::Refused {
            reason: Refusal::SecondFactorRequired { .. }
        }
    ));
    let Reply::Decided {
        request: decided,
        membership: Some(enrolled),
    } = join(
        &runtime,
        &owner,
        decide(
            0x6007,
            &workspace,
            &request.join_request_id,
            JoinRequestDecision::Approve,
        ),
    )
    .await
    else {
        panic!("approval refused");
    };
    assert_eq!(decided.state, JoinRequestState::Approved);
    assert_eq!(decided.decided_by_person_id, Some(person(OWNER)));
    assert_eq!(
        (enrolled.role, enrolled.added_via),
        (OPERATOR, MembershipAddedVia::JoinRequestApproved)
    );
    let stored = stored_request(&runtime, &request.join_request_id).await;
    assert_eq!(
        (&stored[0][3], &stored[0][5]),
        (&text("approved"), &text(person(OWNER)))
    );
    assert_eq!(
        rows(
            &runtime,
            "SELECT role,state,added_via,membership_generation FROM workspace_members WHERE person_id=?",
            vec![text(person(ORG_MANAGER))],
        )
        .await,
        [[
            text("workspace_operator"),
            text("active"),
            text("join_request_approved"),
            SqlValue::Integer(1.try_into().unwrap()),
        ]]
    );
    assert_eq!(
        join(
            &runtime,
            &owner,
            decide(
                0x6008,
                &workspace,
                &request.join_request_id,
                JoinRequestDecision::Decline
            )
        )
        .await,
        refused(Refusal::JoinRequestAlreadyTerminal {})
    );
    assert_eq!(roster(&runtime, &owner, &workspace).await.len(), 3);
    // R46: no live agent approval was made.
    assert_eq!(
        rows(
            &runtime,
            "SELECT COUNT(*) FROM approval_lifecycle_requests",
            vec![]
        )
        .await,
        [[SqlValue::Integer(0.try_into().unwrap())]]
    );
    fixture.host.close().await;
}

/// DA-R3: a requester whose Sign-in standing moved since asking is declined
/// with no enrollment, however the manager answers.
#[tokio::test]
async fn a_changed_requester_standing_declines_without_enrolling() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6101, "Standing").await;
    let manager = caller(&runtime, ORG_MANAGER, OrgRole::Manager, true).await;
    let request = requested(join(&runtime, &manager, ask(0x6102, &workspace)).await);
    set_person_floor(&runtime, ORG_MANAGER, 2, "active").await;
    let Reply::Decided {
        request: decided,
        membership: None,
    } = join(
        &runtime,
        &owner,
        decide(
            0x6103,
            &workspace,
            &request.join_request_id,
            JoinRequestDecision::Approve,
        ),
    )
    .await
    else {
        panic!("expected a terminal decline");
    };
    assert_eq!(decided.state, JoinRequestState::Declined);
    assert_eq!(
        decided.resolution_reason,
        Some(JoinRequestResolution::RequesterStandingChanged)
    );
    let stored = stored_request(&runtime, &request.join_request_id).await;
    assert_eq!(
        (&stored[0][3], &stored[0][4]),
        (&text("declined"), &text("requester_standing_changed"))
    );
    assert_eq!(roster(&runtime, &owner, &workspace).await.len(), 1);
    assert!(
        rows(
            &runtime,
            "SELECT membership_id FROM workspace_members WHERE person_id=?",
            vec![text(person(ORG_MANAGER))],
        )
        .await
        .is_empty()
    );
    fixture.host.close().await;
}

/// DA-R3: adding a requester directly, or archiving the workspace, closes
/// pending requests as superseded; the archive answer says nothing of them.
#[tokio::test]
async fn direct_enrollment_and_archive_supersede_pending_requests() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6201, "Superseding").await;
    let manager = caller(&runtime, ORG_MANAGER, OrgRole::Manager, true).await;
    let first = requested(join(&runtime, &manager, ask(0x6202, &workspace)).await);
    membership(
        &runtime,
        &owner,
        WorkspaceMembershipRequest::AddMember {
            operation_id: op(0x6203),
            workspace_id: workspace.clone(),
            target_person_id: person(ORG_MANAGER),
            role: WorkspaceRole::WorkspaceManager,
        },
    )
    .await;
    let [closed] = my_requests(&runtime, &manager).await.try_into().unwrap();
    assert_eq!(
        (closed.state, closed.resolution_reason),
        (
            JoinRequestState::Superseded,
            Some(JoinRequestResolution::DirectEnrollment)
        )
    );
    let stored = stored_request(&runtime, &first.join_request_id).await;
    assert_eq!(
        (&stored[0][3], &stored[0][4]),
        (&text("superseded"), &text("direct_enrollment"))
    );
    // The direct role stands, not the requested one.
    assert!(
        roster(&runtime, &owner, &workspace)
            .await
            .iter()
            .any(|row| row.person_id == person(ORG_MANAGER)
                && row.role == WorkspaceRole::WorkspaceManager)
    );

    let other = create(&runtime, &owner, 0x6204, "Archived soon").await;
    requested(join(&runtime, &manager, ask(0x6205, &other)).await);
    let archived = org_settings(
        &runtime,
        &owner,
        UpdateOrgWorkspaceSettings {
            operation_id: op(0x6206),
            workspace_id: other.clone(),
            name: None,
            description: FieldPatch::Unchanged {},
            target_state: Some(OrgWorkspaceTargetState::Archived),
        },
    )
    .await;
    let wire = serde_json::to_value(&archived).unwrap();
    assert_eq!(wire["result"], "updated");
    assert_eq!(wire["workspace"].as_object().unwrap().len(), 4, "{wire}");
    let requests = my_requests(&runtime, &manager).await;
    assert_eq!(
        requests[1].resolution_reason,
        Some(JoinRequestResolution::WorkspaceArchived)
    );
    assert_eq!(
        join(&runtime, &manager, ask(0x6207, &other)).await,
        refused(Refusal::WorkspaceArchived {})
    );
    fixture.host.close().await;
}

/// DA-R3/DA-R7: a request expires at exactly fourteen days by the injected
/// clock, recorded by the system clock, which frees the requester to ask
/// again; a retry inside 24 hours answers its original receipt.
#[tokio::test]
async fn requests_expire_at_fourteen_days_and_replay_their_original_receipt() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x6301, "Expiring").await;
    let manager = caller(&runtime, ORG_MANAGER, OrgRole::Manager, false).await;
    let first = requested(join(&runtime, &manager, ask(0x6302, &workspace)).await);
    // The same operation answers its receipt; another intent conflicts.
    assert_eq!(
        requested(join(&runtime, &manager, ask(0x6302, &workspace)).await),
        first
    );
    let other = create(&runtime, &owner, 0x6303, "Elsewhere").await;
    assert_eq!(
        join(&runtime, &manager, ask(0x6302, &other)).await,
        refused(Refusal::OperationConflict {})
    );

    advance(
        &runtime,
        std::time::Duration::from_millis(14 * 24 * 3600 * 1000 - 1),
    );
    assert_eq!(
        my_requests(&runtime, &manager).await[0].state,
        JoinRequestState::Pending
    );
    advance(&runtime, std::time::Duration::from_millis(1));
    let expired = my_requests(&runtime, &manager).await;
    assert_eq!(
        (expired[0].state, expired[0].resolution_reason),
        (
            JoinRequestState::Expired,
            Some(JoinRequestResolution::Expired)
        )
    );
    assert_eq!(
        rows(
            &runtime,
            "SELECT actor_kind,actor_person_id FROM workspace_governance_events WHERE action='join_expired'",
            vec![],
        )
        .await,
        [[text("system_clock"), SqlValue::Null]]
    );
    let again = requested(join(&runtime, &manager, ask(0x6304, &workspace)).await);
    assert_ne!(again.join_request_id, first.join_request_id);
    // Withdrawal: only the requester, and only once.
    let bob = caller(&runtime, BOB, OrgRole::Manager, false).await;
    let withdraw = |operation| Op::WithdrawJoinRequest {
        operation_id: op(operation),
        join_request_id: again.join_request_id.clone(),
    };
    assert_eq!(
        join(&runtime, &bob, withdraw(0x6305)).await,
        refused(Refusal::JoinRequestNotFound {})
    );
    assert_eq!(
        join(&runtime, &manager, withdraw(0x6306)).await,
        Reply::Withdrawn {
            join_request_id: again.join_request_id.clone()
        }
    );
    assert_eq!(
        stored_request(&runtime, &again.join_request_id).await[0][3],
        text("withdrawn")
    );
    assert_eq!(
        join(&runtime, &manager, withdraw(0x6307)).await,
        refused(Refusal::JoinRequestAlreadyTerminal {})
    );
    fixture.host.close().await;
}
