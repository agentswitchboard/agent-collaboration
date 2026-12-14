//! `WorkspaceMembership` on the Tokio host's real store (`workspace-collaboration/DEL-04`,
//! program design sections 4 to 6, checks V3, V5, V6).
use super::support::{Fixture, id, text};
use super::workspace_governance_support::{
    ALICE, BOB, OWNER, OrgRole, SECOND_OWNER, STRANGER, caller, create, governance, integer,
    membership, op, org_settings, person, roster, rows,
};
use central_link_protocol::person_link_rpc::{
    FieldPatch, OrgWorkspaceTargetState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsReply, WorkspaceMembershipRefusal as Refusal,
    WorkspaceMembershipReply as Reply, WorkspaceMembershipRequest as Request,
};
use std::num::NonZeroU32;
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::{MembershipAddedVia, MembershipState, WorkspaceRole};

const MANAGER: WorkspaceRole = WorkspaceRole::WorkspaceManager;
const OPERATOR: WorkspaceRole = WorkspaceRole::WorkspaceOperator;

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

pub(super) fn add(
    operation: u32,
    workspace: &WorkspaceId,
    target: u32,
    role: WorkspaceRole,
) -> Request {
    Request::AddMember {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        target_person_id: person(target),
        role,
    }
}

pub(super) fn leave(operation: u32, workspace: &WorkspaceId) -> Request {
    Request::LeaveWorkspace {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
    }
}

pub(super) fn remove(operation: u32, workspace: &WorkspaceId, target: u32) -> Request {
    Request::RemoveMember {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
        target_person_id: person(target),
    }
}

/// R6/R7: the creator is enrolled once with the fresh create; managers add,
/// re-role and remove; repeats change nothing; a re-add takes the next
/// generation on the same row.
#[tokio::test]
async fn the_creator_manages_a_membership_lifecycle_on_one_row_per_person() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x5001, "Release").await;
    // The same create replayed enrolls nobody twice.
    assert_eq!(create(&runtime, &owner, 0x5001, "Release").await, workspace);
    let members = roster(&runtime, &owner, &workspace).await;
    assert!(matches!(members.as_slice(), [creator]
        if creator.person_id == person(OWNER) && creator.role == MANAGER
            && creator.added_via == MembershipAddedVia::Creator && creator.state == MembershipState::Active));
    let created_events = rows(
        &runtime,
        "SELECT action,origin,new_role FROM workspace_member_events WHERE workspace_id=?",
        vec![text(&workspace)],
    )
    .await;
    assert_eq!(
        created_events,
        [[text("created"), text("creator"), text("workspace_manager")]]
    );

    let Reply::Member { membership: alice } =
        membership(&runtime, &owner, add(0x5002, &workspace, ALICE, OPERATOR)).await
    else {
        panic!("add refused");
    };
    assert_eq!(
        (alice.role, alice.added_via),
        (OPERATOR, MembershipAddedVia::Invite)
    );
    // Same role again: the same record, no new event; another role: refused.
    assert_eq!(
        membership(&runtime, &owner, add(0x5003, &workspace, ALICE, OPERATOR)).await,
        Reply::Member {
            membership: alice.clone()
        }
    );
    assert_eq!(
        membership(&runtime, &owner, add(0x5004, &workspace, ALICE, MANAGER)).await,
        refused(Refusal::AlreadyMember {})
    );
    // Reserved role, an unknown person, and an operator acting as manager.
    assert_eq!(
        membership(
            &runtime,
            &owner,
            add(0x5005, &workspace, BOB, WorkspaceRole::WorkspaceMember)
        )
        .await,
        refused(Refusal::NotPermitted {})
    );
    assert_eq!(
        membership(
            &runtime,
            &owner,
            add(0x5006, &workspace, STRANGER, OPERATOR)
        )
        .await,
        refused(Refusal::TargetPersonInactive {})
    );
    let alice_caller = caller(&runtime, ALICE, OrgRole::Member, true).await;
    assert_eq!(
        membership(
            &runtime,
            &alice_caller,
            add(0x5007, &workspace, BOB, OPERATOR)
        )
        .await,
        refused(Refusal::NotWorkspaceManager {})
    );
    // Admin writes need a fresh second factor; leaving never does.
    let stale_owner = caller(&runtime, OWNER, OrgRole::Owner, false).await;
    assert_eq!(
        membership(
            &runtime,
            &stale_owner,
            add(0x5008, &workspace, BOB, OPERATOR)
        )
        .await,
        refused(Refusal::SecondFactorRequired {
            within_seconds: NonZeroU32::new(3_600).unwrap()
        })
    );

    // The last org-active manager cannot leave, be removed, or step down.
    assert_eq!(
        membership(&runtime, &stale_owner, leave(0x5009, &workspace)).await,
        refused(Refusal::LastWorkspaceManager {})
    );
    assert_eq!(
        membership(&runtime, &owner, remove(0x500a, &workspace, OWNER)).await,
        refused(Refusal::LastWorkspaceManager {})
    );

    assert_eq!(
        membership(&runtime, &owner, remove(0x500b, &workspace, ALICE)).await,
        Reply::Removed {
            workspace_id: workspace.clone(),
            person_id: person(ALICE)
        }
    );
    assert_eq!(
        membership(&runtime, &owner, remove(0x500c, &workspace, ALICE)).await,
        refused(Refusal::TargetNotMember {})
    );
    let Reply::Member {
        membership: readded,
    } = membership(&runtime, &owner, add(0x500d, &workspace, ALICE, MANAGER)).await
    else {
        panic!("re-add refused");
    };
    assert_eq!(readded.membership_id, alice.membership_id);
    assert_eq!(
        rows(
            &runtime,
            "SELECT membership_generation,removed_at FROM workspace_members WHERE person_id=?",
            vec![text(person(ALICE))],
        )
        .await,
        [[integer(2), central_storage::SqlValue::Null]]
    );
    // With a second manager, the owner may now step down.
    assert!(matches!(
        membership(
            &runtime,
            &owner,
            Request::UpdateMemberRole {
                operation_id: op(0x500e),
                workspace_id: workspace.clone(),
                target_person_id: person(OWNER),
                role: OPERATOR,
            },
        )
        .await,
        Reply::Member { membership } if membership.role == OPERATOR
    ));
}

/// R8/V5: an unknown workspace and an unjoined one answer the same
/// `notMember`; only an Org Owner joining sees `workspaceNotFound`.
#[tokio::test]
async fn hidden_and_missing_workspaces_answer_alike_and_owners_join_explicitly() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x5101, "Hidden").await;
    let missing: WorkspaceId = id(0x5199);
    let bob = caller(&runtime, BOB, OrgRole::Member, true).await;
    for target in [&workspace, &missing] {
        for request in [
            add(0x5102, target, ALICE, OPERATOR),
            remove(0x5103, target, OWNER),
            leave(0x5104, target),
            Request::ListMembers {
                workspace_id: target.clone(),
                after: None,
                limit: 10.try_into().unwrap(),
            },
        ] {
            assert_eq!(
                membership(&runtime, &bob, request).await,
                refused(Refusal::NotMember {})
            );
        }
    }
    let join = |operation, workspace: &WorkspaceId| Request::JoinWorkspaceAsOwner {
        operation_id: op(operation),
        workspace_id: workspace.clone(),
    };
    assert_eq!(
        membership(&runtime, &bob, join(0x5105, &workspace)).await,
        refused(Refusal::NotPermitted {})
    );
    let second_owner = caller(&runtime, SECOND_OWNER, OrgRole::Owner, true).await;
    assert_eq!(
        membership(&runtime, &second_owner, join(0x5106, &missing)).await,
        refused(Refusal::WorkspaceNotFound {})
    );
    assert!(matches!(
        membership(&runtime, &second_owner, join(0x5107, &workspace)).await,
        Reply::Member { membership } if membership.role == MANAGER && membership.added_via == MembershipAddedVia::OwnerSelfJoin
    ));
    // A wrong-workspace cursor is refused once the caller is a member.
    let other = create(&runtime, &owner, 0x5108, "Other").await;
    let cursor_from_other = roster(&runtime, &owner, &other).await[0]
        .membership_id
        .clone();
    assert_eq!(
        membership(
            &runtime,
            &owner,
            Request::ListMembers {
                workspace_id: workspace.clone(),
                after: Some(central_link_protocol::person_link_rpc::MembershipCursor {
                    workspace_id: other,
                    membership_id: cursor_from_other,
                }),
                limit: 10.try_into().unwrap(),
            },
        )
        .await,
        refused(Refusal::InvalidCursor {})
    );

    // Archived: no new members or roles; leaving and listing still work.
    assert!(matches!(
        org_settings(
            &runtime,
            &owner,
            UpdateOrgWorkspaceSettings {
                operation_id: op(0x5109),
                workspace_id: workspace.clone(),
                name: None,
                description: FieldPatch::Unchanged {},
                target_state: Some(OrgWorkspaceTargetState::Archived),
            },
        )
        .await,
        UpdateOrgWorkspaceSettingsReply::Updated { .. }
    ));
    assert_eq!(
        membership(&runtime, &owner, add(0x510a, &workspace, ALICE, OPERATOR)).await,
        refused(Refusal::WorkspaceArchived {})
    );
    assert_eq!(
        membership(&runtime, &second_owner, leave(0x510b, &workspace)).await,
        Reply::Left {
            workspace_id: workspace.clone(),
            person_id: person(SECOND_OWNER)
        }
    );
    assert_eq!(roster(&runtime, &owner, &workspace).await.len(), 2);
}

/// R7/V6: a lost Leave answer is recovered by the same caller with the same
/// operation for 24 hours, and never by a changed intent; other writes
/// replay only for active members.
#[tokio::test]
async fn a_lost_leave_reply_is_recovered_for_exactly_twenty_four_hours() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x5201, "Leaving").await;
    let other = create(&runtime, &owner, 0x5202, "Staying").await;
    for target in [&workspace, &other] {
        membership(
            &runtime,
            &owner,
            add(0x5203 + u32::from(target == &other), target, ALICE, MANAGER),
        )
        .await;
    }
    let alice = caller(&runtime, ALICE, OrgRole::Member, false).await;
    let replayed_add = add(0x5210, &other, BOB, OPERATOR);
    let alice_admin = caller(&runtime, ALICE, OrgRole::Member, true).await;
    assert!(matches!(
        membership(&runtime, &alice_admin, replayed_add.clone()).await,
        Reply::Member { .. }
    ));

    runtime.runtime().lose_reply_after_apply(op(0x5220));
    assert!(matches!(
        runtime
            .execute_workspace_membership(&alice, leave(0x5220, &workspace))
            .await,
        Err(central_storage::StoreFailure::AnswerLost)
    ));
    let left = Reply::Left {
        workspace_id: workspace.clone(),
        person_id: person(ALICE),
    };
    assert_eq!(
        membership(&runtime, &alice, leave(0x5220, &workspace)).await,
        left
    );
    // While Alice is still active in `other`, reusing the operation there
    // with another intent is an ordinary conflict.
    assert_eq!(
        membership(&runtime, &alice, leave(0x5220, &other)).await,
        refused(Refusal::OperationConflict {})
    );
    // Removed from `other` too, Alice loses her retained add there at once,
    // and the changed-intent retry is just `notMember`.
    membership(&runtime, &owner, remove(0x5221, &other, ALICE)).await;
    assert_eq!(
        membership(&runtime, &alice_admin, replayed_add).await,
        refused(Refusal::NotMember {})
    );
    assert_eq!(
        membership(&runtime, &alice, leave(0x5220, &other)).await,
        refused(Refusal::NotMember {})
    );

    fixture
        .advance(std::time::Duration::from_secs(24 * 3600 - 1))
        .await;
    assert_eq!(
        membership(&runtime, &alice, leave(0x5220, &workspace)).await,
        left
    );
    fixture.advance(std::time::Duration::from_secs(1)).await;
    assert_eq!(
        membership(&runtime, &alice, leave(0x5220, &workspace)).await,
        refused(Refusal::NotMember {})
    );
}

/// DA-V6: a damaged stored role is never read as some other role.
#[tokio::test]
async fn a_damaged_membership_row_fails_loudly() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x5301, "Damaged").await;
    let damaged = runtime
        .runtime()
        .statement_host()
        .run_batch(central_storage::StatementBatch {
            statements: vec![fleet_runtime_ports::guarded_statements::exact(
                "UPDATE workspace_members SET role='owner' WHERE workspace_id=?",
                vec![text(&workspace)],
            )],
            alarm: central_storage::AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(
        damaged,
        central_storage::BatchOutcome::Applied { .. }
    ));
    assert!(
        runtime
            .execute_workspace_membership(
                &owner,
                Request::ListMembers {
                    workspace_id: workspace,
                    after: None,
                    limit: 1.try_into().unwrap()
                },
            )
            .await
            .is_err()
    );
}
