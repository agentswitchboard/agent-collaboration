//! Damaged and exhausted `workspace_members` rows on the upgraded store
//! (DEL-04 V6): each fails loudly or closed, never filtered or overflowed.
use super::{
    UpgradedCentral, WORKSPACE_MEMBERSHIP, expect_not_member, expect_roles, expect_roster,
    expect_rows, guarded, integer, join, link_refusal, list_body, list_members, person_id, text,
};
use crate::ConformanceResult as Result;
use crate::signin_fixtures::Person;
use central_storage::{CorruptReason, SqlValue, StoreFailure};
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::WorkspaceRole;

/// The largest generation both hosts carry exactly (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const MEMBER_ROW: &str = "019f0000-0000-7000-8000-00000000a291";
const OWNER_REMOVED_ROW: &str = "019f0000-0000-7000-8000-00000000a292";
const ADDER: &str = "019f0000-0000-7000-8000-00000000a293";
const AT: &str = "2030-03-17T17:10:00.000Z";
const INSERT_MEMBER: &str = "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)";
/// The same row with a generation one past `MAX_SAFE_INTEGER`, which no
/// bound value can carry.
const INSERT_MEMBER_PAST_MAX: &str = "INSERT INTO workspace_members (membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES (?,?,?,?,?,9007199254740992,?,?,?,?,?,?)";
const DELETE_MEMBER_ROW: &str = "DELETE FROM workspace_members WHERE membership_id=?";

/// One stored member row, with every column the decoder checks.
struct StoredMember {
    role: &'static str,
    state: &'static str,
    /// `None` stores one past `MAX_SAFE_INTEGER`.
    generation: Option<i64>,
    added_via: &'static str,
    removed: Option<&'static str>,
    removed_by: bool,
}

const VALID: StoredMember = StoredMember {
    role: "workspace_operator",
    state: "active",
    generation: Some(1),
    added_via: "invite",
    removed: None,
    removed_by: false,
};

/// Every damaged value fails the scoped read with its own `corrupt(column)`
/// and fails every person read over it, rather than dropping the row.
pub(super) async fn check_damaged_rows_fail_loudly(
    central: &impl UpgradedCentral,
    owner: &Person,
    member: &Person,
    release: &WorkspaceId,
) -> Result<()> {
    let removal_pair = "workspace_members.removal_pair";
    let generation = "workspace_members.membership_generation";
    #[rustfmt::skip]
    let cases = [
        (StoredMember { role: "owner", ..VALID }, "workspace_members.role"),
        (StoredMember { role: "workspaceOperator", ..VALID }, "workspace_members.role"),
        (StoredMember { state: "left", ..VALID }, "workspace_members.state"),
        (StoredMember { added_via: "migrated", ..VALID }, "workspace_members.added_via"),
        (StoredMember { removed: Some(AT), removed_by: true, ..VALID }, removal_pair),
        (StoredMember { removed: Some(AT), ..VALID }, removal_pair),
        (StoredMember { state: "removed", ..VALID }, removal_pair),
        (StoredMember { state: "removed", removed_by: true, ..VALID }, removal_pair),
        (StoredMember { generation: Some(0), ..VALID }, generation),
        (StoredMember { generation: Some(-1), ..VALID }, generation),
        // Wider than both hosts carry: the store itself refuses the value.
        (StoredMember { generation: None, ..VALID }, "membership_generation"),
    ];
    for (row, column) in cases {
        insert_member(central, member, release, &row).await?;
        let read = central.active_workspace_roles(&person_id(member)?).await?;
        // Central's decoder names its column as a bad value. A value wider than
        // the host carries is refused by the host's own row reader instead:
        // Tokio's reads it as a bad value, the Durable Object cursor as a
        // value of no SQL kind. Either way the read fails on that column.
        let named = match &read {
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue { column: observed },
            }) => observed == column,
            Err(StoreFailure::Corrupt {
                reason: CorruptReason::UnknownKind { column: observed },
            }) => row.generation.is_none() && observed == column,
            _ => false,
        };
        if !named {
            return Err(
                format!("{column}: scoped read gave {read:?}, not corrupt({column})").into(),
            );
        }
        let listed = central
            .person_call(member, "listOrganizationWorkspaces", list_body(central)?)
            .await?;
        let roster = central
            .person_call(owner, WORKSPACE_MEMBERSHIP, list_members(release)?)
            .await?;
        for (call, result) in [("member list", listed), ("owner roster", roster)] {
            if link_refusal(&result) != Some("centralFault") {
                return Err(format!("{column}: {call} did not fail loudly: {result}").into());
            }
        }
        delete_member_row(central).await?;
    }
    // The last safe generation is still a valid, active membership.
    let at_limit = StoredMember {
        generation: Some(MAX_SAFE_INTEGER),
        ..VALID
    };
    insert_member(central, member, release, &at_limit).await?;
    expect_roles(
        central,
        member,
        &[(release, WorkspaceRole::WorkspaceOperator)],
    )
    .await?;
    expect_roster(central, owner, release, 2).await?;
    delete_member_row(central).await?;
    expect_roster(central, owner, release, 1).await
}

/// A removed row at the last generation cannot be reactivated: the Owner's
/// adoption fails closed and leaves the row exactly as stored.
pub(super) async fn check_exhausted_generation_fails_closed(
    central: &impl UpgradedCentral,
    owner: &Person,
    release: &WorkspaceId,
    research: &WorkspaceId,
) -> Result<()> {
    let row = vec![
        text(OWNER_REMOVED_ROW),
        text(research),
        text(&owner.id),
        text("workspace_manager"),
        text("removed"),
        integer(MAX_SAFE_INTEGER)?,
        text("owner_self_join"),
        text(&owner.id),
        text(AT),
        text(&owner.id),
        text(AT),
        text(AT),
    ];
    central.write(guarded(INSERT_MEMBER, row, 1)).await?;
    expect_roles(
        central,
        owner,
        &[(release, WorkspaceRole::WorkspaceManager)],
    )
    .await?;
    let rejoin = central
        .person_call(
            owner,
            WORKSPACE_MEMBERSHIP,
            serde_json::to_value(join(central, research)?)?,
        )
        .await?;
    if link_refusal(&rejoin) != Some("centralFault") {
        return Err(format!("an exhausted generation was reactivated: {rejoin}").into());
    }
    expect_rows(
        central,
        "SELECT state,membership_generation,removed_at FROM workspace_members WHERE membership_id=?",
        vec![text(OWNER_REMOVED_ROW)],
        vec![vec![text("removed"), integer(MAX_SAFE_INTEGER)?, text(AT)]],
        "the exhausted row changed",
    )
    .await?;
    expect_rows(
        central,
        "SELECT COUNT(*) FROM workspace_member_events",
        vec![],
        vec![vec![integer(1)?]],
        "the refused reactivation wrote an event",
    )
    .await?;
    expect_not_member(central, owner, research).await
}

async fn insert_member(
    central: &impl UpgradedCentral,
    member: &Person,
    workspace: &WorkspaceId,
    row: &StoredMember,
) -> Result<()> {
    let mut args = vec![
        text(MEMBER_ROW),
        text(workspace),
        text(&member.id),
        text(row.role),
        text(row.state),
    ];
    let sql = match row.generation {
        Some(generation) => {
            args.push(integer(generation)?);
            INSERT_MEMBER
        }
        None => INSERT_MEMBER_PAST_MAX,
    };
    args.extend([
        text(row.added_via),
        text(ADDER),
        row.removed.map_or(SqlValue::Null, text),
        if row.removed_by {
            text(ADDER)
        } else {
            SqlValue::Null
        },
        text(AT),
        text(AT),
    ]);
    central.write(guarded(sql, args, 1)).await
}

async fn delete_member_row(central: &impl UpgradedCentral) -> Result<()> {
    central
        .write(guarded(DELETE_MEMBER_ROW, vec![text(MEMBER_ROW)], 1))
        .await
}
