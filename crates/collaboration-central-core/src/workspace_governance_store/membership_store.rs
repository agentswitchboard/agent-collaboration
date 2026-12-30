//! Rows of `workspace_members` and `workspace_member_events` (migration 0028).
//! Reads never filter on stored codes: every row is decoded in Rust and a value
//! outside its closed set fails as corrupt.
use central_link_protocol::person_link_rpc::WorkspaceMemberRecord;
use central_storage::{
    GuardedStatement, ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure,
};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::{MembershipId, PersonId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{
    MembershipAddedVia, MembershipGeneration, MembershipState, StoredMembershipColumns,
    WorkspaceRole,
};
use workspace_rules::workspace_membership_machine::{MemberChangeRecord, MembershipCell};

/// Every membership column and the person's floor state in this organization.
macro_rules! select_members {
    ($filter:literal) => {
        concat!(
            "SELECT m.membership_id,m.workspace_id,m.person_id,m.role,m.state,m.membership_generation,m.workspace_auth_epoch,m.added_via,m.added_by_person_id,m.removed_at,m.removed_by_person_id,m.created_at,m.updated_at,f.state AS floor_state FROM workspace_members m LEFT JOIN signin_person_authorization_floors f ON f.organization_id=? AND f.person_id=m.person_id",
            $filter
        )
    };
}

/// One decoded membership row and its person's organization standing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MemberRow {
    pub membership_id: MembershipId,
    pub workspace_id: WorkspaceId,
    pub person_id: PersonId,
    pub role: WorkspaceRole,
    pub state: MembershipState,
    pub generation: MembershipGeneration,
    pub added_via: MembershipAddedVia,
    pub added_by: PersonId,
    pub removed: Option<(Timestamp, PersonId)>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// The person's floor in this organization is active.
    pub org_active: bool,
}

impl MemberRow {
    pub fn cell(&self) -> MembershipCell {
        match self.state {
            MembershipState::Active => MembershipCell::Active {
                role: self.role,
                generation: self.generation,
                added_via: self.added_via,
            },
            MembershipState::Removed => MembershipCell::Removed {
                role: self.role,
                generation: self.generation,
            },
        }
    }

    pub fn is_active(&self) -> bool {
        self.state == MembershipState::Active
    }

    pub fn record(&self) -> WorkspaceMemberRecord {
        WorkspaceMemberRecord {
            membership_id: self.membership_id.clone(),
            workspace_id: self.workspace_id.clone(),
            person_id: self.person_id.clone(),
            role: self.role,
            state: self.state,
            added_via: self.added_via,
            added_by_person_id: self.added_by.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// Every member of one workspace, in membership order.
pub(crate) async fn read_workspace_members(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
) -> Result<Vec<MemberRow>, StoreFailure> {
    const SQL: &str = select_members!(" WHERE m.workspace_id=? ORDER BY m.membership_id");
    let rows = host
        .read(Statement {
            sql: SQL,
            args: vec![text(organization), text(workspace)],
        })
        .await?;
    decode_rows(&rows)
}

/// One page of members after `after`, reading one row ahead.
pub(crate) async fn read_member_page(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
    after: Option<&MembershipId>,
    limit: u16,
) -> Result<Vec<MemberRow>, StoreFailure> {
    const SQL: &str = select_members!(
        " WHERE m.workspace_id=? AND m.membership_id>? ORDER BY m.membership_id LIMIT ?"
    );
    let read_limit = SafeInteger::new(i64::from(limit) + 1)
        .map_err(|_| corrupt("workspace_members.page_limit"))?;
    let rows = host
        .read(Statement {
            sql: SQL,
            args: vec![
                text(organization),
                text(workspace),
                text(after.map_or("", MembershipId::as_str)),
                SqlValue::Integer(read_limit),
            ],
        })
        .await?;
    decode_rows(&rows)
}

/// Every membership one person holds or held, in workspace order.
pub(crate) async fn read_person_memberships(
    host: &impl CentralStore,
    organization: &str,
    person: &PersonId,
) -> Result<Vec<MemberRow>, StoreFailure> {
    const SQL: &str = select_members!(" WHERE m.person_id=? ORDER BY m.workspace_id");
    let rows = host
        .read(Statement {
            sql: SQL,
            args: vec![text(organization), text(person)],
        })
        .await?;
    decode_rows(&rows)
}

/// One person's membership row in one workspace, active or removed.
pub(crate) async fn read_membership(
    host: &impl CentralStore,
    organization: &str,
    workspace: &WorkspaceId,
    person: &PersonId,
) -> Result<Option<MemberRow>, StoreFailure> {
    let rows = host
        .read(membership_lookup(organization, workspace, person))
        .await?;
    decode_membership(&rows)
}

pub(super) fn membership_lookup(
    organization: &str,
    workspace: &WorkspaceId,
    person: &PersonId,
) -> Statement {
    Statement {
        sql: select_members!(" WHERE m.workspace_id=? AND m.person_id=?"),
        args: vec![text(organization), text(workspace), text(person)],
    }
}

pub(super) fn decode_membership(rows: &ReadOutcome) -> Result<Option<MemberRow>, StoreFailure> {
    match decode_rows(rows)?.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(row.clone())),
        _ => Err(corrupt("workspace_members.workspace_person")),
    }
}

fn decode_rows(rows: &ReadOutcome) -> Result<Vec<MemberRow>, StoreFailure> {
    rows.rows.iter().map(|row| decode_row(rows, row)).collect()
}

fn parse<T: TryFrom<String>>(value: &str, field: &'static str) -> Result<T, StoreFailure> {
    T::try_from(value.to_owned()).map_err(|_| corrupt(field))
}

fn optional_text<'row>(
    rows: &'row ReadOutcome,
    row: &'row [SqlValue],
    name: &str,
    field: &'static str,
) -> Result<Option<&'row str>, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(value) => Ok(Some(value)),
        SqlValue::Integer(_) | SqlValue::Blob(_) => Err(corrupt(field)),
    }
}

fn timestamp(value: &str, field: &'static str) -> Result<Timestamp, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}

fn decode_row(rows: &ReadOutcome, row: &[SqlValue]) -> Result<MemberRow, StoreFailure> {
    let code = |name: &str| string(rows, row, name);
    // The one validated interpretation every membership reader shares.
    let membership = StoredMembershipColumns {
        role: code("role")?,
        state: code("state")?,
        membership_generation: match column(rows, row, "membership_generation")? {
            SqlValue::Integer(value) => Some(value.get()),
            SqlValue::Null | SqlValue::Text(_) | SqlValue::Blob(_) => None,
        },
        added_via: code("added_via")?,
        removed_at: optional_text(rows, row, "removed_at", "workspace_members.removed_at")?,
        removed_by_person_id: optional_text(
            rows,
            row,
            "removed_by_person_id",
            "workspace_members.removed_by_person_id",
        )?,
    }
    .decode()
    .map_err(|column| corrupt(column.stored_name()))?;
    let org_active = match optional_text(
        rows,
        row,
        "floor_state",
        "signin_person_authorization_floors.state",
    )? {
        Some("active") => true,
        Some("inactive") | None => false,
        Some(_) => return Err(corrupt("signin_person_authorization_floors.state")),
    };
    Ok(MemberRow {
        membership_id: parse(code("membership_id")?, "workspace_members.membership_id")?,
        workspace_id: parse(code("workspace_id")?, "workspace_members.workspace_id")?,
        person_id: parse(code("person_id")?, "workspace_members.person_id")?,
        role: membership.role,
        state: membership.state,
        generation: membership.generation,
        added_via: membership.added_via,
        added_by: parse(
            code("added_by_person_id")?,
            "workspace_members.added_by_person_id",
        )?,
        removed: membership.removed,
        created_at: timestamp(code("created_at")?, "workspace_members.created_at")?,
        updated_at: timestamp(code("updated_at")?, "workspace_members.updated_at")?,
        org_active,
    })
}

/// How many Workspace Managers other than `person` are active in the
/// workspace and in the organization.
pub(crate) fn other_org_active_managers(members: &[MemberRow], person: &PersonId) -> usize {
    members
        .iter()
        .filter(|member| {
            &member.person_id != person
                && member.is_active()
                && member.org_active
                && member.role == WorkspaceRole::WorkspaceManager
        })
        .count()
}

/// The row a membership change leaves, and the statement that writes it.
pub(crate) struct PlannedMember {
    pub row: MemberRow,
    pub statement: GuardedStatement,
}

/// Write `next` over `existing` (or a new row with `minted`), as `actor` at `now`. Every write
/// starts or advances the row's `workspace_auth_epoch`. Only
/// `workspace_governance::membership_revocation_planner` calls this, so no membership write
/// commits without its revocation-log row.
pub(crate) fn plan_member(
    existing: Option<&MemberRow>,
    workspace: &WorkspaceId,
    person: &PersonId,
    next: MembershipCell,
    actor: &PersonId,
    minted: MembershipId,
    now: Timestamp,
) -> Result<PlannedMember, StoreFailure> {
    let (role, state, generation, added_via, added_by, removed) = match next {
        MembershipCell::Active {
            role,
            generation,
            added_via,
        } => {
            // A row keeps its adder unless it is (re)joining.
            let added_by = match existing {
                Some(row) if row.is_active() => row.added_by.clone(),
                Some(_) | None => actor.clone(),
            };
            (
                role,
                MembershipState::Active,
                generation,
                added_via,
                added_by,
                None,
            )
        }
        MembershipCell::Removed { role, generation } => {
            let row = existing.ok_or_else(|| corrupt("workspace_members.removal"))?;
            (
                role,
                MembershipState::Removed,
                generation,
                row.added_via,
                row.added_by.clone(),
                Some((now, actor.clone())),
            )
        }
        MembershipCell::Absent => return Err(corrupt("workspace_members.absent")),
    };
    let at = format_utc_millis(now);
    let removed_at = removed
        .as_ref()
        .map_or(SqlValue::Null, |(at, _)| text(format_utc_millis(*at)));
    let removed_by = removed.as_ref().map_or(SqlValue::Null, |(_, by)| text(by));
    let generation_value = SqlValue::Integer(
        SafeInteger::new(generation.to_stored())
            .map_err(|_| corrupt("workspace_members.membership_generation"))?,
    );
    let (row, statement) = match existing {
        None => {
            let statement = exact(
                "INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at,workspace_auth_epoch) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,1)",
                vec![
                    text(&minted),
                    text(workspace),
                    text(person),
                    text(role.as_stored()),
                    text(state.as_stored()),
                    generation_value,
                    text(added_via.as_stored()),
                    text(&added_by),
                    removed_at,
                    removed_by,
                    text(&at),
                    text(&at),
                ],
            );
            (
                MemberRow {
                    membership_id: minted,
                    workspace_id: workspace.clone(),
                    person_id: person.clone(),
                    role,
                    state,
                    generation,
                    added_via,
                    added_by,
                    removed,
                    created_at: now,
                    updated_at: now,
                    org_active: true,
                },
                statement,
            )
        }
        Some(current) => {
            let prior_generation = SqlValue::Integer(
                SafeInteger::new(current.generation.to_stored())
                    .map_err(|_| corrupt("workspace_members.membership_generation"))?,
            );
            let statement = exact(
                "UPDATE workspace_members SET role=?,state=?,membership_generation=?,added_via=?,added_by_person_id=?,removed_at=?,removed_by_person_id=?,updated_at=?,workspace_auth_epoch=workspace_auth_epoch+1 WHERE membership_id=? AND state=? AND membership_generation=?",
                vec![
                    text(role.as_stored()),
                    text(state.as_stored()),
                    generation_value,
                    text(added_via.as_stored()),
                    text(&added_by),
                    removed_at,
                    removed_by,
                    text(&at),
                    text(&current.membership_id),
                    text(current.state.as_stored()),
                    prior_generation,
                ],
            );
            (
                MemberRow {
                    role,
                    state,
                    generation,
                    added_via,
                    added_by,
                    removed,
                    updated_at: now,
                    ..current.clone()
                },
                statement,
            )
        }
    };
    Ok(PlannedMember { row, statement })
}

/// One `workspace_member_events` row.
pub(crate) fn plan_member_event(
    event_id: &str,
    workspace: &WorkspaceId,
    target: &PersonId,
    actor: &PersonId,
    change: MemberChangeRecord,
    now: Timestamp,
) -> GuardedStatement {
    let at = format_utc_millis(now);
    let role =
        |role: Option<WorkspaceRole>| role.map_or(SqlValue::Null, |role| text(role.as_stored()));
    exact(
        "INSERT INTO workspace_member_events(event_id,workspace_id,target_person_id,actor_person_id,action,prior_role,new_role,origin,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
        vec![
            text(event_id),
            text(workspace),
            text(target),
            text(actor),
            text(change.action.as_stored()),
            role(change.prior_role),
            role(change.new_role),
            text(change.origin.as_stored()),
            text(&at),
            text(&at),
        ],
    )
}

#[cfg(test)]
#[path = "membership_store_test.rs"]
mod tests;
