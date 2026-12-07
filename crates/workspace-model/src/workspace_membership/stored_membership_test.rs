use super::{MembershipColumn, StoredMembershipColumns};
use crate::workspace_membership::{MembershipAddedVia, MembershipState, WorkspaceRole};

const AT: &str = "2030-03-17T17:10:00.000Z";
const PERSON: &str = "019f0000-0000-7000-8000-00000000a003";

const ACTIVE: StoredMembershipColumns<'static> = StoredMembershipColumns {
    role: "workspace_operator",
    state: "active",
    membership_generation: Some(2),
    added_via: "invite",
    removed_at: None,
    removed_by_person_id: None,
};

#[test]
fn well_formed_rows_decode_with_their_role_only_while_active() {
    let active = ACTIVE.decode().unwrap();
    assert_eq!(active.active_role(), Some(WorkspaceRole::WorkspaceOperator));
    assert_eq!(active.generation.get(), 2);
    assert_eq!(active.added_via, MembershipAddedVia::Invite);
    let removed = StoredMembershipColumns {
        state: "removed",
        removed_at: Some(AT),
        removed_by_person_id: Some(PERSON),
        ..ACTIVE
    }
    .decode()
    .unwrap();
    assert_eq!(removed.state, MembershipState::Removed);
    assert_eq!(removed.active_role(), None);
    assert_eq!(removed.removed.unwrap().1.as_str(), PERSON);
}

/// DA-R11: every damaged value names its own column; none is read as some
/// other, eligible row.
#[test]
fn every_damaged_value_fails_on_its_own_column() {
    use MembershipColumn as Column;
    let cases = [
        (
            StoredMembershipColumns {
                role: "owner",
                ..ACTIVE
            },
            Column::Role,
        ),
        (
            StoredMembershipColumns {
                role: "workspaceOperator",
                ..ACTIVE
            },
            Column::Role,
        ),
        (
            StoredMembershipColumns {
                state: "left",
                ..ACTIVE
            },
            Column::State,
        ),
        (
            StoredMembershipColumns {
                added_via: "migrated",
                ..ACTIVE
            },
            Column::AddedVia,
        ),
        (
            StoredMembershipColumns {
                membership_generation: Some(0),
                ..ACTIVE
            },
            Column::MembershipGeneration,
        ),
        (
            StoredMembershipColumns {
                membership_generation: Some(-1),
                ..ACTIVE
            },
            Column::MembershipGeneration,
        ),
        (
            StoredMembershipColumns {
                membership_generation: Some(9_007_199_254_740_992),
                ..ACTIVE
            },
            Column::MembershipGeneration,
        ),
        (
            StoredMembershipColumns {
                membership_generation: None,
                ..ACTIVE
            },
            Column::MembershipGeneration,
        ),
        (
            StoredMembershipColumns {
                removed_at: Some(AT),
                ..ACTIVE
            },
            Column::RemovalPair,
        ),
        (
            StoredMembershipColumns {
                removed_by_person_id: Some(PERSON),
                ..ACTIVE
            },
            Column::RemovalPair,
        ),
        (
            StoredMembershipColumns {
                state: "removed",
                ..ACTIVE
            },
            Column::RemovalPair,
        ),
        (
            StoredMembershipColumns {
                state: "removed",
                removed_at: Some(AT),
                ..ACTIVE
            },
            Column::RemovalPair,
        ),
        (
            StoredMembershipColumns {
                state: "removed",
                removed_at: Some("yesterday"),
                removed_by_person_id: Some(PERSON),
                ..ACTIVE
            },
            Column::RemovedAt,
        ),
        (
            StoredMembershipColumns {
                state: "removed",
                removed_at: Some(AT),
                removed_by_person_id: Some("someone"),
                ..ACTIVE
            },
            Column::RemovedByPersonId,
        ),
    ];
    for (columns, expected) in cases {
        assert_eq!(columns.decode(), Err(expected), "{columns:?}");
    }
    assert_eq!(
        MembershipColumn::RemovalPair.stored_name(),
        "workspace_members.removal_pair"
    );
}
