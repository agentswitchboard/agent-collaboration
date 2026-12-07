//! Concurrent manager races on the Workerd host's real store
//! (`workspace-collaboration/DEL-04` V3): both calls are in flight to the
//! organization's Durable Object before either is answered, and Central's
//! organization turn decides which lands first. The twin of the Tokio host's cases.
use super::support::{Fixture, text};
use super::workspace_governance_support::{
    ALICE, OWNER, OrgRole, caller, create, governance, membership, person, rows,
};
use super::workspace_membership::{add, leave, remove};
use central_link_protocol::person_link_rpc::{
    WorkspaceMembershipRefusal as Refusal, WorkspaceMembershipReply as Reply,
};
use central_storage::SqlValue;
use workspace_model::workspace_membership::{MembershipState, WorkspaceRole};

const MANAGER: WorkspaceRole = WorkspaceRole::WorkspaceManager;

/// Each person's state and remover in one workspace, by person.
const MEMBER_STATES: &str = "SELECT person_id,state,removed_by_person_id FROM workspace_members \
     WHERE workspace_id=? ORDER BY person_id";

/// The two remaining managers both leave at once: exactly one leaves and the
/// other, now the last manager, is refused; one active manager remains.
#[tokio::test]
async fn competing_self_leaves_leave_exactly_one_manager() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let alice = caller(&runtime, ALICE, OrgRole::Member, true).await;
    for (base, owner_polled_first) in [(0x5600, true), (0x5610, false)] {
        let workspace = create(&runtime, &owner, base + 1, &format!("Leave race {base:x}")).await;
        let added = membership(&runtime, &owner, add(base + 2, &workspace, ALICE, MANAGER)).await;
        assert!(matches!(added, Reply::Member { .. }), "{added:?}");
        let owner_leaves = membership(&runtime, &owner, leave(base + 3, &workspace));
        let alice_leaves = membership(&runtime, &alice, leave(base + 4, &workspace));
        let (owner_reply, alice_reply) = if owner_polled_first {
            tokio::join!(owner_leaves, alice_leaves)
        } else {
            let (alice_reply, owner_reply) = tokio::join!(alice_leaves, owner_leaves);
            (owner_reply, alice_reply)
        };
        let last_manager = Reply::Refused {
            reason: Refusal::LastWorkspaceManager {},
        };
        let (stayed, left, left_reply) = match (&owner_reply, &alice_reply) {
            (Reply::Left { .. }, refused) if refused == &last_manager => {
                (ALICE, OWNER, &owner_reply)
            }
            (refused, Reply::Left { .. }) if refused == &last_manager => {
                (OWNER, ALICE, &alice_reply)
            }
            other => panic!("expected one leave and one last-manager refusal, got {other:?}"),
        };
        assert_eq!(
            left_reply,
            &Reply::Left {
                workspace_id: workspace.clone(),
                person_id: person(left),
            }
        );
        let mut expected = vec![
            vec![
                text(person(stayed)),
                text(MembershipState::Active.as_stored()),
                SqlValue::Null,
            ],
            vec![
                text(person(left)),
                text(MembershipState::Removed.as_stored()),
                text(person(left)),
            ],
        ];
        expected.sort_by_key(|row| format!("{:?}", row[0]));
        assert_eq!(
            rows(&runtime, MEMBER_STATES, vec![text(&workspace)]).await,
            expected
        );
    }
    fixture.host.close().await;
}

/// Two managers remove each other at once: the caller is checked before the
/// target, so exactly one removal stands and the other remover, removed by
/// then, is answered `notMember` and touches nobody.
#[tokio::test]
async fn concurrent_mutual_removal_leaves_exactly_one_survivor() {
    let fixture = Fixture::new().await;
    let runtime = governance(&fixture).await;
    let owner = caller(&runtime, OWNER, OrgRole::Owner, true).await;
    let alice = caller(&runtime, ALICE, OrgRole::Member, true).await;
    for (base, owner_polled_first) in [(0x5700, true), (0x5710, false)] {
        let workspace = create(&runtime, &owner, base + 1, &format!("Remove race {base:x}")).await;
        let added = membership(&runtime, &owner, add(base + 2, &workspace, ALICE, MANAGER)).await;
        assert!(matches!(added, Reply::Member { .. }), "{added:?}");
        let owner_removes = membership(&runtime, &owner, remove(base + 3, &workspace, ALICE));
        let alice_removes = membership(&runtime, &alice, remove(base + 4, &workspace, OWNER));
        let (owner_reply, alice_reply) = if owner_polled_first {
            tokio::join!(owner_removes, alice_removes)
        } else {
            let (alice_reply, owner_reply) = tokio::join!(alice_removes, owner_removes);
            (owner_reply, alice_reply)
        };
        let not_member = Reply::Refused {
            reason: Refusal::NotMember {},
        };
        let (survivor, removed, survivor_reply) = match (&owner_reply, &alice_reply) {
            (Reply::Removed { .. }, refused) if refused == &not_member => {
                (OWNER, ALICE, &owner_reply)
            }
            (refused, Reply::Removed { .. }) if refused == &not_member => {
                (ALICE, OWNER, &alice_reply)
            }
            other => panic!("expected one removal and one notMember, got {other:?}"),
        };
        assert_eq!(
            survivor_reply,
            &Reply::Removed {
                workspace_id: workspace.clone(),
                person_id: person(removed),
            }
        );
        let mut expected = vec![
            vec![
                text(person(survivor)),
                text(MembershipState::Active.as_stored()),
                SqlValue::Null,
            ],
            vec![
                text(person(removed)),
                text(MembershipState::Removed.as_stored()),
                text(person(survivor)),
            ],
        ];
        expected.sort_by_key(|row| format!("{:?}", row[0]));
        assert_eq!(
            rows(&runtime, MEMBER_STATES, vec![text(&workspace)]).await,
            expected
        );
    }
    fixture.host.close().await;
}
