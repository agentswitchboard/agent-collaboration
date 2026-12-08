//! `ListMembers` pages and mutual removal on the Workerd host's real store
//! (`workspace-collaboration/DEL-04` V3): the twin of the Tokio host's cases.
use super::support::{Fixture, text};
use super::workspace_governance_support::{
    ALICE, BOB, OWNER, OrgRole, caller, create, governance, membership, person, roster, rows,
};
use super::workspace_membership::{add, remove};
use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipRefusal as Refusal, WorkspaceMembershipReply as Reply,
    WorkspaceMembershipRequest as Request,
};
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

/// Pages follow membership order with a cursor naming its own workspace;
/// together they hold every member exactly once.
#[tokio::test]
async fn member_pages_follow_membership_order_to_the_last_page() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let workspace = create(&runtime, &owner, 0x5401, "Paged").await;
    for (operation, target) in [(0x5402, ALICE), (0x5403, BOB)] {
        let added = membership(
            &runtime,
            &owner,
            add(
                operation,
                &workspace,
                target,
                WorkspaceRole::WorkspaceOperator,
            ),
        )
        .await;
        assert!(matches!(added, Reply::Member { .. }), "{added:?}");
    }
    let page = |after| Request::ListMembers {
        workspace_id: workspace.clone(),
        after,
        limit: 2.try_into().unwrap(),
    };
    let Reply::MembersPage {
        members: first,
        next: Some(cursor),
    } = membership(&runtime, &owner, page(None)).await
    else {
        panic!("expected a first page with a cursor");
    };
    assert_eq!(cursor.workspace_id, workspace);
    assert_eq!(
        Some(&cursor.membership_id),
        first.last().map(|m| &m.membership_id)
    );
    let Reply::MembersPage {
        members: second,
        next: None,
    } = membership(&runtime, &owner, page(Some(cursor))).await
    else {
        panic!("expected a last page");
    };
    let paged: Vec<_> = first.into_iter().chain(second).collect();
    assert_eq!(paged.len(), 3);
    assert_eq!(paged, roster(&runtime, &owner, &workspace).await);
    assert!(
        paged
            .windows(2)
            .all(|pair| pair[0].membership_id < pair[1].membership_id)
    );
    fixture.host.close().await;
}

/// Two managers removing each other: the caller is checked before the
/// target, so whichever removal lands first stands and the other remover,
/// now removed, is answered `notMember` rather than touching anyone.
#[tokio::test]
async fn mutual_removal_checks_the_caller_first_in_either_order() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let alice = caller(&runtime, ALICE, OrgRole::Member, true).await;
    for (base, first, second, survivor, removed) in [
        (0x5500, &owner, &alice, OWNER, ALICE),
        (0x5510, &alice, &owner, ALICE, OWNER),
    ] {
        let workspace = create(&runtime, &owner, base + 1, &format!("Mutual {base:x}")).await;
        let manager = WorkspaceRole::WorkspaceManager;
        let added = membership(&runtime, &owner, add(base + 2, &workspace, ALICE, manager)).await;
        assert!(matches!(added, Reply::Member { .. }), "{added:?}");
        assert_eq!(
            membership(&runtime, first, remove(base + 3, &workspace, removed)).await,
            Reply::Removed {
                workspace_id: workspace.clone(),
                person_id: person(removed)
            }
        );
        assert_eq!(
            membership(&runtime, second, remove(base + 4, &workspace, survivor)).await,
            Reply::Refused {
                reason: Refusal::NotMember {}
            }
        );
        assert_eq!(
            rows(
                &runtime,
                "SELECT person_id,state,removed_by_person_id FROM workspace_members WHERE workspace_id=? ORDER BY person_id",
                vec![text(&workspace)],
            )
            .await,
            {
                let mut expected = vec![
                    vec![
                        text(person(survivor)),
                        text(MembershipState::Active.as_stored()),
                        central_storage::SqlValue::Null,
                    ],
                    vec![
                        text(person(removed)),
                        text(MembershipState::Removed.as_stored()),
                        text(person(survivor)),
                    ],
                ];
                expected.sort_by_key(|row| format!("{:?}", row[0]));
                expected
            }
        );
    }
    fixture.host.close().await;
}
