//! `workspace_join` rows of the durable action approval envelope and the
//! governance audit (migration 0028, `initiative/D119`). Every row is decoded
//! and its outcome checked in Rust; damage fails as corrupt.
use central_link_protocol::person_link_rpc::{MyJoinRequestRecord, WorkspaceJoinRequestRecord};
use central_storage::{
    GuardedStatement, ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure,
};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, json, string},
    workspace_decode_error::corrupt,
};
use serde::{Deserialize, Serialize};
use workspace_ids::{JoinRequestId, PersonId, SessionApprovalId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{
    DurableActionKind, GovernanceActorKind, GovernanceEventAction, GovernanceSubjectKind, JoinNote,
    JoinRequestResolution, JoinRequestState, WorkspaceRole,
};
use workspace_rules::workspace_join_request_machine::JoinRequestStatus;

/// How long a request waits for a decision.
pub(crate) const JOIN_REQUEST_LIFETIME_DAYS: i64 = 14;

macro_rules! select_join_requests {
    ($filter:literal) => {
        concat!(
            "SELECT approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at FROM durable_action_approvals",
            $filter
        )
    };
}

/// The typed `detail_json` of a `workspace_join` row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkspaceJoinDetail {
    requested_role: WorkspaceRole,
    // Central always writes the key; a row without it is damaged.
    #[serde(deserialize_with = "Option::deserialize")]
    note: Option<JoinNote>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct JoinRequestRow {
    pub id: JoinRequestId,
    pub workspace_id: WorkspaceId,
    pub requester: PersonId,
    pub org_revision: i64,
    pub person_revision: i64,
    pub status: JoinRequestStatus,
    pub decided_by: Option<PersonId>,
    pub decided_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub requested_role: WorkspaceRole,
    pub note: Option<JoinNote>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One request the machine ended, the statements that record it, and whether
/// the requester joins.
pub(crate) struct EndedJoinRequest {
    pub row: JoinRequestRow,
    pub statements: Vec<GuardedStatement>,
    pub enroll_requester: bool,
}

impl JoinRequestRow {
    /// Pending at or after its expiry: the turn that reads it ends it.
    pub fn is_due(&self, now: Timestamp) -> bool {
        self.status == JoinRequestStatus::Pending && now >= self.expires_at
    }

    pub fn mine(&self) -> MyJoinRequestRecord {
        MyJoinRequestRecord {
            join_request_id: self.id.clone(),
            workspace_id: self.workspace_id.clone(),
            requested_role: self.requested_role,
            note: self.note.clone(),
            state: self.status.state(),
            resolution_reason: self.status.resolution(),
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }

    pub fn managed(&self) -> WorkspaceJoinRequestRecord {
        WorkspaceJoinRequestRecord {
            join_request_id: self.id.clone(),
            workspace_id: self.workspace_id.clone(),
            requester_person_id: self.requester.clone(),
            requested_role: self.requested_role,
            note: self.note.clone(),
            state: self.status.state(),
            resolution_reason: self.status.resolution(),
            decided_by_person_id: self.decided_by.clone(),
            decided_at: self.decided_at,
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

pub(crate) async fn read_join_request(
    host: &impl CentralStore,
    id: &JoinRequestId,
) -> Result<Option<JoinRequestRow>, StoreFailure> {
    // Session approvals share the envelope; their ids are never join requests.
    let rows = read(
        host,
        select_join_requests!(" WHERE approval_id=? AND kind='workspace_join'"),
        vec![text(id)],
    )
    .await?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(row.clone())),
        _ => Err(corrupt("durable_action_approvals.approval_id")),
    }
}

/// Every request one person made for one workspace.
pub(crate) async fn read_requests_for(
    host: &impl CentralStore,
    workspace: &WorkspaceId,
    requester: &PersonId,
) -> Result<Vec<JoinRequestRow>, StoreFailure> {
    read(
        host,
        select_join_requests!(
            " WHERE kind='workspace_join' AND workspace_id=? AND requester_person_id=? ORDER BY approval_id"
        ),
        vec![text(workspace), text(requester)],
    )
    .await
}

/// Which requests one page lists.
pub(crate) enum JoinRequestScope<'scope> {
    Requester(&'scope PersonId),
    Workspace(&'scope WorkspaceId),
}

/// One page in request order after `after`, reading one row ahead.
pub(crate) async fn read_request_page(
    host: &impl CentralStore,
    scope: &JoinRequestScope<'_>,
    after: Option<&JoinRequestId>,
    limit: u16,
) -> Result<Vec<JoinRequestRow>, StoreFailure> {
    let read_limit = SqlValue::Integer(
        SafeInteger::new(i64::from(limit) + 1)
            .map_err(|_| corrupt("durable_action_approvals.page_limit"))?,
    );
    let after = text(after.map_or("", JoinRequestId::as_str));
    match scope {
        JoinRequestScope::Requester(person) => read(
            host,
            select_join_requests!(
                " WHERE kind='workspace_join' AND requester_person_id=? AND approval_id>? ORDER BY approval_id LIMIT ?"
            ),
            vec![text(person), after, read_limit],
        )
        .await,
        JoinRequestScope::Workspace(workspace) => read(
            host,
            select_join_requests!(
                " WHERE kind='workspace_join' AND workspace_id=? AND approval_id>? ORDER BY approval_id LIMIT ?"
            ),
            vec![text(workspace), after, read_limit],
        )
        .await,
    }
}

/// The pending requests in scope.
pub(crate) async fn read_pending(
    host: &impl CentralStore,
    scope: &JoinRequestScope<'_>,
) -> Result<Vec<JoinRequestRow>, StoreFailure> {
    // The state filter selects candidates on the pending index; each row is
    // still decoded and rechecked before it changes.
    let rows = match scope {
        JoinRequestScope::Requester(person) => read(
            host,
            select_join_requests!(
                " WHERE kind='workspace_join' AND requester_person_id=? AND state='pending' ORDER BY approval_id"
            ),
            vec![text(person)],
        )
        .await?,
        JoinRequestScope::Workspace(workspace) => read(
            host,
            select_join_requests!(
                " WHERE kind='workspace_join' AND workspace_id=? AND state='pending' ORDER BY approval_id"
            ),
            vec![text(workspace)],
        )
        .await?,
    };
    if rows
        .iter()
        .any(|row| row.status != JoinRequestStatus::Pending)
    {
        return Err(corrupt("durable_action_approvals.state"));
    }
    Ok(rows)
}

async fn read(
    host: &impl CentralStore,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Result<Vec<JoinRequestRow>, StoreFailure> {
    let rows = host.read(Statement { sql, args }).await?;
    rows.rows.iter().map(|row| decode_row(&rows, row)).collect()
}

fn optional<'row>(
    rows: &'row ReadOutcome,
    row: &'row [SqlValue],
    name: &str,
) -> Result<Option<&'row str>, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(value) => Ok(Some(value)),
        SqlValue::Integer(_) | SqlValue::Blob(_) => Err(corrupt("durable_action_approvals.column")),
    }
}

fn integer(rows: &ReadOutcome, row: &[SqlValue], name: &str) -> Result<i64, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Integer(value) if value.get() > 0 => Ok(value.get()),
        SqlValue::Integer(_) | SqlValue::Null | SqlValue::Text(_) | SqlValue::Blob(_) => {
            Err(corrupt("durable_action_approvals.revision"))
        }
    }
}

fn parse<T: std::str::FromStr>(value: &str, field: &'static str) -> Result<T, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}

fn decode_row(rows: &ReadOutcome, row: &[SqlValue]) -> Result<JoinRequestRow, StoreFailure> {
    let code = |name: &str| string(rows, row, name);
    // Every read filters on workspace_join; any other kind here is damage.
    if DurableActionKind::from_stored(code("kind")?) != Ok(DurableActionKind::WorkspaceJoin) {
        return Err(corrupt("durable_action_approvals.kind"));
    }
    let state = JoinRequestState::from_stored(code("state")?)
        .map_err(|_| corrupt("durable_action_approvals.state"))?;
    let resolution = optional(rows, row, "resolution_reason")?
        .map(JoinRequestResolution::from_stored)
        .transpose()
        .map_err(|_| corrupt("durable_action_approvals.resolution_reason"))?;
    let decided_by = optional(rows, row, "decided_by_person_id")?
        .map(|value| parse(value, "durable_action_approvals.decided_by_person_id"))
        .transpose()?;
    let decided_at = optional(rows, row, "decided_at")?
        .map(|value| parse(value, "durable_action_approvals.decided_at"))
        .transpose()?;
    state
        .check_resolution(resolution)
        .and_then(|()| state.check_decision(decided_by.is_some(), decided_at.is_some()))
        .map_err(|_| corrupt("durable_action_approvals.outcome"))?;
    let status = match (state, resolution) {
        (JoinRequestState::Pending, None) => JoinRequestStatus::Pending,
        (state, Some(resolution)) => JoinRequestStatus::Ended { state, resolution },
        (_, None) => return Err(corrupt("durable_action_approvals.outcome")),
    };
    let detail: WorkspaceJoinDetail =
        json(code("detail_json")?, "durable_action_approvals.detail_json")?;
    Ok(JoinRequestRow {
        id: parse(code("approval_id")?, "durable_action_approvals.approval_id")?,
        workspace_id: parse(
            code("workspace_id")?,
            "durable_action_approvals.workspace_id",
        )?,
        requester: parse(
            code("requester_person_id")?,
            "durable_action_approvals.requester_person_id",
        )?,
        org_revision: integer(rows, row, "requester_org_revision")?,
        person_revision: integer(rows, row, "requester_person_revision")?,
        status,
        decided_by,
        decided_at,
        expires_at: parse(code("expires_at")?, "durable_action_approvals.expires_at")?,
        requested_role: detail.requested_role,
        note: detail.note,
        created_at: parse(code("created_at")?, "durable_action_approvals.created_at")?,
        updated_at: parse(code("updated_at")?, "durable_action_approvals.updated_at")?,
    })
}

fn safe(value: i64, field: &'static str) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| corrupt(field))
}

pub(crate) fn plan_insert(row: &JoinRequestRow) -> Result<GuardedStatement, StoreFailure> {
    let detail = serde_json::to_string(&WorkspaceJoinDetail {
        requested_role: row.requested_role,
        note: row.note.clone(),
    })
    .map_err(|_| corrupt("durable_action_approvals.detail_json"))?;
    Ok(exact(
        "INSERT INTO durable_action_approvals(approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at) VALUES (?,?,?,?,?,?,'pending',NULL,NULL,NULL,?,?,?,?)",
        vec![
            text(&row.id),
            text(DurableActionKind::WorkspaceJoin.as_stored()),
            text(&row.workspace_id),
            text(&row.requester),
            safe(row.org_revision, "requester_org_revision")?,
            safe(row.person_revision, "requester_person_revision")?,
            text(format_utc_millis(row.expires_at)),
            text(detail),
            text(format_utc_millis(row.created_at)),
            text(format_utc_millis(row.updated_at)),
        ],
    ))
}

/// End a pending row. Only a still-pending row changes.
pub(crate) fn plan_end(row: &JoinRequestRow) -> Result<GuardedStatement, StoreFailure> {
    let resolution = row
        .status
        .resolution()
        .ok_or_else(|| corrupt("durable_action_approvals.resolution_reason"))?;
    let decided_at = row
        .decided_at
        .ok_or_else(|| corrupt("durable_action_approvals.decided_at"))?;
    Ok(exact(
        "UPDATE durable_action_approvals SET state=?,resolution_reason=?,decided_by_person_id=?,decided_at=?,updated_at=? WHERE approval_id=? AND state='pending'",
        vec![
            text(row.status.state().as_stored()),
            text(resolution.as_stored()),
            row.decided_by.as_ref().map_or(SqlValue::Null, text),
            text(format_utc_millis(decided_at)),
            text(format_utc_millis(row.updated_at)),
            text(&row.id),
        ],
    ))
}

/// Who caused one governance event.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GovernanceActor<'actor> {
    Person(&'actor PersonId),
    SystemClock,
}

/// What one governance event is about.
pub(crate) enum GovernanceSubject<'subject> {
    JoinRequest(&'subject JoinRequestRow),
    OrgWorkspaceSettings,
    /// A session approval; its id is recorded in `join_request_id`, the
    /// envelope's approval id column, and its Mac owner as the requester.
    SessionApproval {
        id: &'subject SessionApprovalId,
        owner: &'subject PersonId,
    },
}

pub(crate) fn plan_governance_event(
    event_id: &str,
    workspace: &WorkspaceId,
    actor: GovernanceActor<'_>,
    subject: GovernanceSubject<'_>,
    action: GovernanceEventAction,
    detail: &impl Serialize,
    now: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    let at = format_utc_millis(now);
    let (actor_kind, actor_person) = match actor {
        GovernanceActor::Person(person) => (GovernanceActorKind::Person, text(person)),
        GovernanceActor::SystemClock => (GovernanceActorKind::SystemClock, SqlValue::Null),
    };
    let (subject_kind, request, requester) = match subject {
        GovernanceSubject::JoinRequest(row) => (
            GovernanceSubjectKind::JoinRequest,
            text(&row.id),
            text(&row.requester),
        ),
        GovernanceSubject::OrgWorkspaceSettings => (
            GovernanceSubjectKind::OrgWorkspaceSettings,
            SqlValue::Null,
            SqlValue::Null,
        ),
        GovernanceSubject::SessionApproval { id, owner } => (
            GovernanceSubjectKind::SessionApproval,
            text(id),
            text(owner),
        ),
    };
    let detail = serde_json::to_string(detail)
        .map_err(|_| corrupt("workspace_governance_events.detail_json"))?;
    Ok(exact(
        "INSERT INTO workspace_governance_events(event_id,workspace_id,actor_kind,actor_person_id,subject_kind,join_request_id,requester_person_id,action,detail_json,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        vec![
            text(event_id),
            text(workspace),
            text(actor_kind.as_stored()),
            actor_person,
            text(subject_kind.as_stored()),
            request,
            requester,
            text(action.as_stored()),
            text(detail),
            text(&at),
            text(&at),
        ],
    ))
}

#[cfg(test)]
#[path = "join_request_store_test.rs"]
mod tests;
