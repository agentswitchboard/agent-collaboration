//! `session_admission` and `session_full_access` rows of the durable action
//! approval envelope (migration 0028, `initiative/D119`, owner decision P1).
//! Every read filters on these two kinds, every row is decoded and its outcome
//! rechecked in Rust, and every change replaces exactly the state and detail it
//! read, so a concurrent decision or a second use changes nothing.
use central_link_protocol::person_link_rpc::{
    SessionActionApprovalRecord, SessionApprovalKind, SessionApprovalSubject,
    SessionFullAccessTarget,
};
use central_storage::{
    GuardedStatement, ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure,
};
use fleet_identity_protocol::{EnrollmentId, SessionAdmissionDetail};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, json, string},
    workspace_decode_error::corrupt,
};
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, MachineId, PersonId, SessionApprovalId, WorkspaceId};
use workspace_model::workspace_membership::{
    DurableActionKind, JoinNote, JoinRequestResolution, JoinRequestState,
};
use workspace_model::{ResourceName, Timestamp};
use workspace_rules::session_approval_machine::SessionApprovalStatus;

macro_rules! select_session_approvals {
    ($filter:literal) => {
        concat!(
            "SELECT d.approval_id AS approval_id, \
             d.kind AS kind, \
             d.workspace_id AS workspace_id, w.name AS workspace_name, \
             d.requester_person_id AS requester_person_id, \
             d.requester_org_revision AS requester_org_revision, \
             d.requester_person_revision AS requester_person_revision, \
             d.state AS state, \
             d.resolution_reason AS resolution_reason, \
             d.decided_by_person_id AS decided_by_person_id, \
             d.decided_at AS decided_at, \
             d.expires_at AS expires_at, \
             d.detail_json AS detail_json, \
             d.created_at AS created_at, \
             d.updated_at AS updated_at \
             FROM durable_action_approvals AS d \
             LEFT JOIN directory_workspaces AS w ON w.workspace_id = d.workspace_id \
             WHERE d.kind IN ('session_admission','session_full_access')",
            $filter
        )
    };
}

/// The typed `detail_json` of a `session_full_access` row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionFullAccessDetail {
    machine_id: MachineId,
    enrollment_id: EnrollmentId,
    target: SessionFullAccessTarget,
    // Central always writes every key; a row without one is damaged.
    #[serde(deserialize_with = "Option::deserialize")]
    requested_by_session_id: Option<CentralSessionId>,
    #[serde(deserialize_with = "Option::deserialize")]
    note: Option<JoinNote>,
    #[serde(deserialize_with = "Option::deserialize")]
    consumed_at: Option<Timestamp>,
}

/// One decoded session approval row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SessionApprovalRow {
    pub id: SessionApprovalId,
    pub workspace_id: WorkspaceId,
    pub workspace_name: ResourceName,
    /// The Mac owner the approval was raised for.
    pub owner: PersonId,
    pub org_revision: i64,
    pub person_revision: i64,
    pub status: SessionApprovalStatus,
    pub decided_by: Option<PersonId>,
    pub decided_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub subject: SessionApprovalSubject,
    pub consumed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// The state and detail text as read, so a change replaces only them.
    stored: Option<(JoinRequestState, String)>,
}

impl SessionApprovalRow {
    /// A fresh pending approval, not yet stored.
    #[expect(clippy::too_many_arguments, reason = "one row binds every column")]
    pub fn pending(
        id: SessionApprovalId,
        workspace_id: WorkspaceId,
        workspace_name: ResourceName,
        owner: PersonId,
        revisions: (i64, i64),
        machine_id: MachineId,
        enrollment_id: EnrollmentId,
        subject: SessionApprovalSubject,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Self {
        Self {
            id,
            workspace_id,
            workspace_name,
            owner,
            org_revision: revisions.0,
            person_revision: revisions.1,
            status: SessionApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            expires_at,
            machine_id,
            enrollment_id,
            subject,
            consumed_at: None,
            created_at: now,
            updated_at: now,
            stored: None,
        }
    }

    /// This stored row moved to `status` at `now`, still replacing only what
    /// was read.
    pub fn moved_to(&self, status: SessionApprovalStatus, now: Timestamp) -> Self {
        Self {
            status,
            updated_at: now,
            ..self.clone()
        }
    }

    /// Pending at or after its expiry: the turn that reads it ends it.
    pub fn is_due(&self, now: Timestamp) -> bool {
        self.status == SessionApprovalStatus::Pending && now >= self.expires_at
    }

    pub fn grant_is_usable_at(&self, now: Timestamp) -> bool {
        matches!(
            self.status,
            SessionApprovalStatus::Approved { consumed: false }
        ) && self.decided_at.is_some_and(|decision| {
            now < workspace_model::workspace_membership::approved_usable_until(
                self.expires_at,
                decision,
            )
        })
    }

    pub fn kind(&self) -> SessionApprovalKind {
        self.subject.kind()
    }

    /// Whether the live organization and person Sign-in revisions are still the
    /// ones this approval pinned when it was raised (D119, P1): any move since
    /// fails a decision or a use closed.
    pub fn pins_revisions(&self, org_revision: i64, person_revision: i64) -> bool {
        (self.org_revision, self.person_revision) == (org_revision, person_revision)
    }

    pub fn record(&self) -> SessionActionApprovalRecord {
        SessionActionApprovalRecord {
            approval_id: self.id.clone(),
            workspace_id: self.workspace_id.clone(),
            workspace_name: self.workspace_name.clone(),
            machine_id: self.machine_id.clone(),
            enrollment_id: self.enrollment_id.clone(),
            owner_person_id: self.owner.clone(),
            subject: self.subject.clone(),
            state: self.status.state(),
            resolution_reason: self.status.resolution(),
            decided_by_person_id: self.decided_by.clone(),
            decided_at: self.decided_at,
            consumed_at: self.consumed_at,
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }

    fn detail_json(&self) -> Result<(DurableActionKind, String), StoreFailure> {
        let fail = |_| corrupt("durable_action_approvals.detail_json");
        match &self.subject {
            SessionApprovalSubject::SessionAdmission {
                agent_session_id,
                harness,
            } => SessionAdmissionDetail {
                machine_id: self.machine_id.clone(),
                enrollment_id: self.enrollment_id.clone(),
                agent_session_id: agent_session_id.clone(),
                harness: harness.clone(),
                consumed_at: self.consumed_at,
            }
            .to_stored()
            .map(|detail| (DurableActionKind::SessionAdmission, detail))
            .map_err(fail),
            SessionApprovalSubject::SessionFullAccess {
                target,
                requested_by_session_id,
                note,
            } => serde_json::to_string(&SessionFullAccessDetail {
                machine_id: self.machine_id.clone(),
                enrollment_id: self.enrollment_id.clone(),
                target: target.clone(),
                requested_by_session_id: requested_by_session_id.clone(),
                note: note.clone(),
                consumed_at: self.consumed_at,
            })
            .map(|detail| (DurableActionKind::SessionFullAccess, detail))
            .map_err(fail),
        }
    }
}

pub(crate) async fn read_session_approval(
    host: &impl CentralStore,
    id: &SessionApprovalId,
) -> Result<Option<SessionApprovalRow>, StoreFailure> {
    let rows = read(
        host,
        select_session_approvals!(" AND d.approval_id=?"),
        vec![text(id)],
    )
    .await?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(row.clone())),
        _ => Err(corrupt("durable_action_approvals.approval_id")),
    }
}

/// A missing approval and a different machine owner's approval are indistinguishable.
pub(crate) async fn read_for_owner(
    host: &impl CentralStore,
    id: &SessionApprovalId,
    owner: &PersonId,
) -> Result<Option<SessionApprovalRow>, StoreFailure> {
    Ok(read_session_approval(host, id)
        .await?
        .filter(|row| &row.owner == owner))
}

/// Candidates for a retry. Consumption is recorded in the typed detail,
/// so an approved row still needs its use and expiry checked by the caller.
pub(crate) async fn read_open_for(
    host: &impl CentralStore,
    owner: &PersonId,
    workspace: &WorkspaceId,
    kind: DurableActionKind,
) -> Result<Vec<SessionApprovalRow>, StoreFailure> {
    read(
        host,
        select_session_approvals!(
            " AND d.requester_person_id=? AND d.kind=? AND d.workspace_id=? AND d.state IN ('pending','approved') ORDER BY d.approval_id"
        ),
        vec![text(owner), text(kind.as_stored()), text(workspace)],
    )
    .await
}

/// Every pending approval raised for one owner.
pub(crate) async fn read_owner_pending(
    skipped: &mut fleet_runtime_ports::SkippedStoredRows,
    host: &impl CentralStore,
    owner: &PersonId,
) -> Result<Vec<SessionApprovalRow>, StoreFailure> {
    read_display(
        skipped,
        host,
        select_session_approvals!(
            " AND d.requester_person_id=? AND d.state='pending' ORDER BY d.approval_id"
        ),
        vec![text(owner)],
    )
    .await
}

/// One page of the owner's approvals after `after`, optionally in one
/// workspace and of one kind, reading one row ahead.
pub(crate) async fn read_owner_page(
    skipped: &mut fleet_runtime_ports::SkippedStoredRows,
    host: &impl CentralStore,
    owner: &PersonId,
    workspace: Option<&WorkspaceId>,
    kind: Option<SessionApprovalKind>,
    after: Option<&SessionApprovalId>,
    limit: u16,
) -> Result<Vec<SessionApprovalRow>, StoreFailure> {
    let read_limit = SqlValue::Integer(
        SafeInteger::new(i64::from(limit) + 1)
            .map_err(|_| corrupt("durable_action_approvals.page_limit"))?,
    );
    let workspace = text(workspace.map_or("", WorkspaceId::as_str));
    let kind = text(kind.map_or("", |kind| stored_kind(kind).as_stored()));
    read_display(skipped,
        host,
        select_session_approvals!(
            " AND d.requester_person_id=? AND (?='' OR d.workspace_id=?) AND (?='' OR d.kind=?) AND d.approval_id>? ORDER BY d.approval_id LIMIT ?"
        ),
        vec![
            text(owner),
            workspace.clone(),
            workspace,
            kind.clone(),
            kind,
            text(after.map_or("", SessionApprovalId::as_str)),
            read_limit,
        ],
    )
    .await
}

pub(crate) const fn stored_kind(kind: SessionApprovalKind) -> DurableActionKind {
    match kind {
        SessionApprovalKind::SessionAdmission => DurableActionKind::SessionAdmission,
        SessionApprovalKind::SessionFullAccess => DurableActionKind::SessionFullAccess,
    }
}

async fn read(
    host: &impl CentralStore,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Result<Vec<SessionApprovalRow>, StoreFailure> {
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

pub(crate) fn decode_row(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<SessionApprovalRow, StoreFailure> {
    let code = |name: &str| string(rows, row, name);
    let kind = DurableActionKind::from_stored(code("kind")?)
        .map_err(|_| corrupt("durable_action_approvals.kind"))?;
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
    let detail_text = code("detail_json")?;
    let detail_field = "durable_action_approvals.detail_json";
    let (machine_id, enrollment_id, subject, consumed_at) = match kind {
        DurableActionKind::SessionAdmission => {
            let detail = SessionAdmissionDetail::from_stored(detail_text)
                .map_err(|_| corrupt(detail_field))?;
            (
                detail.machine_id,
                detail.enrollment_id,
                SessionApprovalSubject::SessionAdmission {
                    agent_session_id: detail.agent_session_id,
                    harness: detail.harness,
                },
                detail.consumed_at,
            )
        }
        DurableActionKind::SessionFullAccess => {
            let detail: SessionFullAccessDetail = json(detail_text, detail_field)?;
            (
                detail.machine_id,
                detail.enrollment_id,
                SessionApprovalSubject::SessionFullAccess {
                    target: detail.target,
                    requested_by_session_id: detail.requested_by_session_id,
                    note: detail.note,
                },
                detail.consumed_at,
            )
        }
        DurableActionKind::WorkspaceJoin | DurableActionKind::McpToolCall => {
            return Err(corrupt("durable_action_approvals.kind"));
        }
    };
    let status = match (state, resolution) {
        (JoinRequestState::Pending, None) => SessionApprovalStatus::Pending,
        (JoinRequestState::Approved, Some(JoinRequestResolution::ManagerApproved)) => {
            SessionApprovalStatus::Approved {
                consumed: consumed_at.is_some(),
            }
        }
        (
            JoinRequestState::Declined | JoinRequestState::Withdrawn | JoinRequestState::Expired,
            Some(resolution),
        ) => SessionApprovalStatus::Closed { state, resolution },
        _ => return Err(corrupt("durable_action_approvals.outcome")),
    };
    if consumed_at.is_some() && state != JoinRequestState::Approved {
        return Err(corrupt(detail_field));
    }
    let SqlValue::Text(raw) = column(rows, row, "workspace_name")? else {
        return Err(corrupt("durable_action_approvals.workspace_id"));
    };
    let workspace_name =
        ResourceName::try_from(raw.to_owned()).map_err(|_| corrupt("directory_workspaces.name"))?;
    if workspace_name.as_str() != raw {
        return Err(corrupt("directory_workspaces.name"));
    }
    Ok(SessionApprovalRow {
        workspace_name,
        id: parse(code("approval_id")?, "durable_action_approvals.approval_id")?,
        workspace_id: parse(
            code("workspace_id")?,
            "durable_action_approvals.workspace_id",
        )?,
        owner: parse(
            code("requester_person_id")?,
            "durable_action_approvals.requester_person_id",
        )?,
        org_revision: integer(rows, row, "requester_org_revision")?,
        person_revision: integer(rows, row, "requester_person_revision")?,
        status,
        decided_by,
        decided_at,
        expires_at: parse(code("expires_at")?, "durable_action_approvals.expires_at")?,
        machine_id,
        enrollment_id,
        subject,
        consumed_at,
        created_at: parse(code("created_at")?, "durable_action_approvals.created_at")?,
        updated_at: parse(code("updated_at")?, "durable_action_approvals.updated_at")?,
        stored: Some((state, detail_text.to_owned())),
    })
}

fn safe(value: i64, field: &'static str) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| corrupt(field))
}

pub(crate) fn plan_insert(row: &SessionApprovalRow) -> Result<GuardedStatement, StoreFailure> {
    let (kind, detail) = row.detail_json()?;
    Ok(exact(
        "INSERT INTO durable_action_approvals(approval_id,kind,workspace_id,requester_person_id,requester_org_revision,requester_person_revision,state,resolution_reason,decided_by_person_id,decided_at,expires_at,detail_json,created_at,updated_at) VALUES (?,?,?,?,?,?,'pending',NULL,NULL,NULL,?,?,?,?)",
        vec![
            text(&row.id),
            text(kind.as_stored()),
            text(&row.workspace_id),
            text(&row.owner),
            safe(row.org_revision, "requester_org_revision")?,
            safe(row.person_revision, "requester_person_revision")?,
            text(format_utc_millis(row.expires_at)),
            text(detail),
            text(format_utc_millis(row.created_at)),
            text(format_utc_millis(row.updated_at)),
        ],
    ))
}

/// Write `next`, the machine's successor of the stored row: only the exact
/// state and detail that were read change.
pub(crate) fn plan_change(next: &SessionApprovalRow) -> Result<GuardedStatement, StoreFailure> {
    let (read_state, read_detail) = next
        .stored
        .as_ref()
        .ok_or_else(|| corrupt("durable_action_approvals.stored"))?;
    let (_, detail) = next.detail_json()?;
    Ok(exact(
        "UPDATE durable_action_approvals SET state=?,resolution_reason=?,decided_by_person_id=?,decided_at=?,detail_json=?,updated_at=? WHERE approval_id=? AND kind IN ('session_admission','session_full_access') AND state=? AND detail_json=?",
        vec![
            text(next.status.state().as_stored()),
            next.status
                .resolution()
                .map_or(SqlValue::Null, |reason| text(reason.as_stored())),
            next.decided_by.as_ref().map_or(SqlValue::Null, text),
            next.decided_at
                .map_or(SqlValue::Null, |at| text(format_utc_millis(at))),
            text(detail),
            text(format_utc_millis(next.updated_at)),
            text(&next.id),
            text(read_state.as_stored()),
            text(read_detail),
        ],
    ))
}

#[cfg(test)]
#[path = "session_approval_store_test.rs"]
mod tests;

async fn read_display(
    skipped: &mut fleet_runtime_ports::SkippedStoredRows,
    host: &impl CentralStore,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Result<Vec<SessionApprovalRow>, StoreFailure> {
    let rows = host.read(Statement { sql, args }).await?;
    skipped.display_rows(&rows, "approval_id", |row| decode_row(&rows, row))
}
