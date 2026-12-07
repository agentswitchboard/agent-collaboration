use super::{MemberRow, decode_row, other_org_active_managers, plan_member};
use central_storage::{ReadOutcome, SafeInteger, SqlValue};
use workspace_model::workspace_membership::{
    MembershipAddedVia, MembershipGeneration, MembershipState, WorkspaceRole,
};
use workspace_rules::workspace_membership_machine::MembershipCell;

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000a001";
const MEMBERSHIP: &str = "019f0000-0000-7000-8000-00000000a002";
const PERSON: &str = "019f0000-0000-7000-8000-00000000a003";
const MANAGER: &str = "019f0000-0000-7000-8000-00000000a004";
const AT: &str = "2026-12-06T10:00:00.000Z";

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

fn integer(value: i64) -> SqlValue {
    SqlValue::Integer(SafeInteger::new(value).unwrap())
}

/// One stored row, as the joined member read returns it.
fn stored(overrides: &[(&str, SqlValue)]) -> ReadOutcome {
    let mut columns = vec![
        ("membership_id", text(MEMBERSHIP)),
        ("workspace_id", text(WORKSPACE)),
        ("person_id", text(PERSON)),
        ("role", text("workspace_operator")),
        ("state", text("active")),
        ("membership_generation", integer(2)),
        ("added_via", text("invite")),
        ("added_by_person_id", text(MANAGER)),
        ("removed_at", SqlValue::Null),
        ("removed_by_person_id", SqlValue::Null),
        ("created_at", text(AT)),
        ("updated_at", text(AT)),
        ("floor_state", text("active")),
    ];
    for (name, value) in overrides {
        let column = columns
            .iter_mut()
            .find(|(column, _)| column == name)
            .unwrap();
        column.1 = value.clone();
    }
    ReadOutcome {
        columns: columns.iter().map(|(name, _)| (*name).to_owned()).collect(),
        rows: vec![columns.into_iter().map(|(_, value)| value).collect()],
    }
}

fn decode(overrides: &[(&str, SqlValue)]) -> Result<MemberRow, central_storage::StoreFailure> {
    let rows = stored(overrides);
    decode_row(&rows, &rows.rows[0])
}

#[test]
fn a_stored_row_decodes_to_its_wire_record() {
    let row = decode(&[]).unwrap();
    assert_eq!(row.role, WorkspaceRole::WorkspaceOperator);
    assert_eq!(row.generation.get(), 2);
    assert!(row.org_active);
    let record = serde_json::to_value(row.record()).unwrap();
    assert_eq!(record["role"], "workspaceOperator");
    assert_eq!(record["addedVia"], "invite");
    assert!(record.get("membershipGeneration").is_none(), "{record}");
    let removed = decode(&[
        ("state", text("removed")),
        ("removed_at", text(AT)),
        ("removed_by_person_id", text(MANAGER)),
        ("floor_state", SqlValue::Null),
    ])
    .unwrap();
    assert_eq!(removed.state, MembershipState::Removed);
    assert!(!removed.org_active);
}

/// DA-V6: every stored code, generation and removal pair is checked; no
/// damaged row is silently read as some other row.
#[test]
fn damaged_rows_fail_as_corrupt() {
    for overrides in [
        vec![("role", text("workspaceManager"))],
        vec![("role", text("owner"))],
        vec![("state", text("left"))],
        vec![("added_via", text("migrated"))],
        vec![("membership_generation", integer(0))],
        vec![("membership_generation", integer(-1))],
        vec![("membership_generation", text("1"))],
        vec![("membership_generation", SqlValue::Null)],
        vec![("removed_at", text(AT))],
        vec![("removed_by_person_id", text(MANAGER))],
        vec![("state", text("removed")), ("removed_at", text(AT))],
        vec![("state", text("removed"))],
        vec![("person_id", text("not-a-uuid"))],
        vec![("created_at", text("yesterday"))],
        vec![("floor_state", text("suspended"))],
    ] {
        assert!(decode(&overrides).is_err(), "{overrides:?}");
    }
}

fn member(
    person: &str,
    role: WorkspaceRole,
    state: MembershipState,
    org_active: bool,
) -> MemberRow {
    MemberRow {
        person_id: person.parse().unwrap(),
        role,
        state,
        org_active,
        ..decode(&[]).unwrap()
    }
}

/// The last-manager guard counts only other managers active in both the
/// workspace and the organization.
#[test]
fn other_org_active_managers_counts_only_live_managers_besides_the_target() {
    let manager = WorkspaceRole::WorkspaceManager;
    let target: workspace_ids::PersonId = PERSON.parse().unwrap();
    let members = [
        member(PERSON, manager, MembershipState::Active, true),
        member(
            "019f0000-0000-7000-8000-00000000b001",
            manager,
            MembershipState::Active,
            true,
        ),
        member(
            "019f0000-0000-7000-8000-00000000b002",
            manager,
            MembershipState::Active,
            false,
        ),
        member(
            "019f0000-0000-7000-8000-00000000b003",
            manager,
            MembershipState::Removed,
            true,
        ),
        member(
            "019f0000-0000-7000-8000-00000000b004",
            WorkspaceRole::WorkspaceOperator,
            MembershipState::Active,
            true,
        ),
    ];
    assert_eq!(other_org_active_managers(&members, &target), 1);
    assert_eq!(other_org_active_managers(&members[..1], &target), 0);
}

/// A re-add reuses the row id and guards the update on the generation it read.
#[test]
fn reactivation_updates_the_same_row_guarded_by_its_prior_generation() {
    let removed = decode(&[
        ("state", text("removed")),
        ("removed_at", text(AT)),
        ("removed_by_person_id", text(MANAGER)),
    ])
    .unwrap();
    let now = "2026-12-07T10:00:00Z".parse().unwrap();
    let next = MembershipCell::Active {
        role: WorkspaceRole::WorkspaceManager,
        generation: MembershipGeneration::from_stored(3).unwrap(),
        added_via: MembershipAddedVia::Invite,
    };
    let planned = plan_member(
        Some(&removed),
        &removed.workspace_id,
        &removed.person_id,
        next,
        &MANAGER.parse().unwrap(),
        "019f0000-0000-7000-8000-00000000ffff".parse().unwrap(),
        now,
    )
    .unwrap();
    assert_eq!(planned.row.membership_id, removed.membership_id);
    assert_eq!(planned.row.generation.get(), 3);
    assert_eq!(planned.row.removed, None);
    assert!(
        planned
            .statement
            .statement
            .sql
            .starts_with("UPDATE workspace_members")
    );
    assert_eq!(planned.statement.statement.args.last(), Some(&integer(2)));
    assert_eq!(
        planned.statement.statement.args[planned.statement.statement.args.len() - 2],
        text("removed")
    );
}
