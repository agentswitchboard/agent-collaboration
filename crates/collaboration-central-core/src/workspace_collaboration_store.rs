//! Portable SQL storage access for bilateral workspace collaborations, shared-thread
//! invitations, and live checkpoint reads across Tokio SQLite and Cloudflare DO SQLite.
use central_storage::{
    GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement, StoreFailure,
};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::{
    MachineId, PersonId, SessionRef, ThreadId, WorkspaceCollaborationId, WorkspaceId,
};
use workspace_model::Timestamp;
use workspace_model::workspace_collaboration_wire::{
    CanonicalWorkspacePair, SharedThreadCursor, SharedThreadInvitationView,
    SharedThreadInvitationViewParts, WorkspaceCollaborationState, WorkspaceCollaborationView,
    WorkspaceCollaborationViewParts,
};
use workspace_rules::workspace_collaboration_checkpoints::MachineWorkspaceAllowance;
use workspace_rules::workspace_collaboration_machine::{
    WorkspaceCollaborationPhase, WorkspaceCollaborationRecord,
};

pub(crate) const SELECT_WORKSPACE_EXISTS_SQL: &str =
    include_str!("workspace_collaboration_sql/select_workspace_exists.sql");
pub(crate) const SELECT_COLLABORATION_BY_ID_SQL: &str =
    include_str!("workspace_collaboration_sql/select_collaboration_by_id.sql");
pub(crate) const SELECT_COLLABORATION_BY_PAIR_SQL: &str =
    include_str!("workspace_collaboration_sql/select_collaboration_by_pair.sql");
pub(crate) const INSERT_COLLABORATION_SQL: &str =
    include_str!("workspace_collaboration_sql/insert_collaboration.sql");
pub(crate) const UPDATE_COLLABORATION_TRANSITION_SQL: &str =
    include_str!("workspace_collaboration_sql/update_collaboration_transition.sql");
pub(crate) const LIST_COLLABORATIONS_FOR_WORKSPACE_SQL: &str =
    include_str!("workspace_collaboration_sql/list_collaborations_for_workspace.sql");
pub(crate) const SELECT_SHARED_THREAD_EXISTS_SQL: &str =
    include_str!("workspace_collaboration_sql/select_shared_thread_exists.sql");
pub(crate) const INSERT_SHARED_THREAD_SQL: &str =
    include_str!("workspace_collaboration_sql/insert_shared_thread.sql");
pub(crate) const DELETE_SHARED_THREAD_SQL: &str =
    include_str!("workspace_collaboration_sql/delete_shared_thread.sql");
pub(crate) const LIST_SHARED_THREADS_BY_INVITED_SQL: &str =
    include_str!("workspace_collaboration_sql/list_shared_threads_by_invited.sql");
pub(crate) const LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL: &str =
    include_str!("workspace_collaboration_sql/list_shared_threads_by_invited_after.sql");
pub(crate) const LIST_SHARED_THREADS_BY_HOST_SQL: &str =
    include_str!("workspace_collaboration_sql/list_shared_threads_by_host.sql");
pub(crate) const LIST_SHARED_THREADS_BY_HOST_AFTER_SQL: &str =
    include_str!("workspace_collaboration_sql/list_shared_threads_by_host_after.sql");
pub(crate) const SELECT_SESSION_HOME_WORKSPACE_SQL: &str =
    include_str!("workspace_collaboration_sql/select_session_home_workspace.sql");
pub(crate) const SELECT_MACHINE_ALLOWANCE_STATE_SQL: &str =
    include_str!("workspace_collaboration_sql/select_machine_allowance_state.sql");

pub(crate) async fn workspace_exists<Host: CentralStore>(
    store: &Host,
    workspace_id: &WorkspaceId,
) -> Result<bool, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_WORKSPACE_EXISTS_SQL,
            args: vec![text(workspace_id)],
        })
        .await?;
    Ok(!rows.rows.is_empty())
}

pub(crate) async fn read_collaboration_by_id<Host: CentralStore>(
    store: &Host,
    collaboration_id: &WorkspaceCollaborationId,
) -> Result<Option<WorkspaceCollaborationRecord>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_COLLABORATION_BY_ID_SQL,
            args: vec![text(collaboration_id)],
        })
        .await?;
    decode_optional_collaboration(&rows)
}

pub(crate) async fn read_collaboration_by_pair<Host: CentralStore>(
    store: &Host,
    pair: &CanonicalWorkspacePair,
) -> Result<Option<WorkspaceCollaborationRecord>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_COLLABORATION_BY_PAIR_SQL,
            args: vec![text(pair.workspace_a_id()), text(pair.workspace_b_id())],
        })
        .await?;
    decode_optional_collaboration(&rows)
}

pub(crate) async fn list_collaborations_for_workspace<Host: CentralStore>(
    store: &Host,
    workspace_id: &WorkspaceId,
    state: Option<WorkspaceCollaborationState>,
    after_collaboration_id: Option<&WorkspaceCollaborationId>,
    limit_plus_one: u16,
) -> Result<Vec<WorkspaceCollaborationView>, StoreFailure> {
    let limit = i64::from(limit_plus_one)
        .try_into()
        .map_err(|_| corrupt("workspace_collaborations.limit"))?;
    let rows = store
        .read(Statement {
            sql: LIST_COLLABORATIONS_FOR_WORKSPACE_SQL,
            args: vec![
                text(workspace_id),
                optional_text(state.map(WorkspaceCollaborationState::as_str)),
                optional_text(after_collaboration_id.map(WorkspaceCollaborationId::as_str)),
                SqlValue::Integer(limit),
            ],
        })
        .await?;
    rows.rows
        .iter()
        .map(|row| decode_collaboration_view(&rows, row))
        .collect()
}

pub(crate) fn plan_insert_collaboration(record: &WorkspaceCollaborationRecord) -> GuardedStatement {
    let view = record.to_view();
    exact(
        INSERT_COLLABORATION_SQL,
        vec![
            text(view.collaboration_id()),
            text(view.workspace_a_id()),
            text(view.workspace_b_id()),
            text(view.state().as_str()),
            text(view.proposed_by_workspace_id()),
            text(view.proposed_by_person_id()),
            optional_text(view.accepted_by_workspace_id().map(WorkspaceId::as_str)),
            optional_text(view.accepted_by_person_id().map(PersonId::as_str)),
            optional_timestamp(view.accepted_at()),
            optional_text(view.revoked_by_workspace_id().map(WorkspaceId::as_str)),
            optional_text(view.revoked_by_person_id().map(PersonId::as_str)),
            optional_timestamp(view.revoked_at()),
            text(format_utc_millis(view.created_at())),
            text(format_utc_millis(view.updated_at())),
        ],
    )
}

pub(crate) fn plan_update_collaboration_transition(
    next: &WorkspaceCollaborationRecord,
    previous_state: WorkspaceCollaborationState,
) -> GuardedStatement {
    let (acc_ws, acc_person, acc_at, rev_ws, rev_person, rev_at) = match next.phase() {
        WorkspaceCollaborationPhase::Proposed => (None, None, None, None, None, None),
        WorkspaceCollaborationPhase::Active {
            accepted_by_workspace_id,
            accepted_by_person_id,
            accepted_at,
        } => (
            Some(accepted_by_workspace_id.as_str()),
            Some(accepted_by_person_id.as_str()),
            Some(*accepted_at),
            None,
            None,
            None,
        ),
        WorkspaceCollaborationPhase::Revoked {
            accepted,
            revoked_by_workspace_id,
            revoked_by_person_id,
            revoked_at,
        } => (
            accepted
                .as_ref()
                .map(|a| a.accepted_by_workspace_id.as_str()),
            accepted.as_ref().map(|a| a.accepted_by_person_id.as_str()),
            accepted.as_ref().map(|a| a.accepted_at),
            Some(revoked_by_workspace_id.as_str()),
            Some(revoked_by_person_id.as_str()),
            Some(*revoked_at),
        ),
    };
    exact(
        UPDATE_COLLABORATION_TRANSITION_SQL,
        vec![
            text(next.state().as_str()),
            optional_text(acc_ws),
            optional_text(acc_person),
            optional_timestamp(acc_at),
            optional_text(rev_ws),
            optional_text(rev_person),
            optional_timestamp(rev_at),
            text(format_utc_millis(next.updated_at())),
            text(next.collaboration_id()),
            text(previous_state.as_str()),
        ],
    )
}

pub(crate) async fn read_shared_thread_invitation_collaboration_id<Host: CentralStore>(
    store: &Host,
    host_workspace_id: &WorkspaceId,
    thread_id: &ThreadId,
    invited_workspace_id: &WorkspaceId,
) -> Result<Option<WorkspaceCollaborationId>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_SHARED_THREAD_EXISTS_SQL,
            args: vec![
                text(host_workspace_id),
                text(thread_id),
                text(invited_workspace_id),
            ],
        })
        .await?;
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    let collaboration_id = parse_field(
        string(&rows, row, "collaboration_id")?,
        "workspace_shared_threads.collaboration_id",
    )?;
    Ok(Some(collaboration_id))
}

pub(crate) async fn verify_shared_thread_invitation_for_collaboration<Host: CentralStore>(
    store: &Host,
    host_workspace_id: &WorkspaceId,
    thread_id: &ThreadId,
    invited_workspace_id: &WorkspaceId,
    expected_collaboration_id: Option<&WorkspaceCollaborationId>,
) -> Result<bool, StoreFailure> {
    let Some(stored_collaboration_id) = read_shared_thread_invitation_collaboration_id(
        store,
        host_workspace_id,
        thread_id,
        invited_workspace_id,
    )
    .await?
    else {
        return Ok(false);
    };
    match expected_collaboration_id {
        Some(expected) if &stored_collaboration_id == expected => Ok(true),
        _ => Err(corrupt("workspace_shared_threads.collaboration_id")),
    }
}

pub(crate) fn plan_insert_shared_thread(
    view: &SharedThreadInvitationView,
    now: Timestamp,
) -> GuardedStatement {
    let now_str = format_utc_millis(now);
    exact(
        INSERT_SHARED_THREAD_SQL,
        vec![
            text(view.host_workspace_id()),
            text(view.thread_id()),
            text(view.invited_workspace_id()),
            text(view.collaboration_id()),
            text(view.invited_by_person_id()),
            text(format_utc_millis(view.invited_at())),
            text(&now_str),
            text(&now_str),
        ],
    )
}

pub(crate) fn plan_delete_shared_thread(
    host_workspace_id: &WorkspaceId,
    thread_id: &ThreadId,
    invited_workspace_id: &WorkspaceId,
) -> GuardedStatement {
    GuardedStatement {
        statement: Statement {
            sql: DELETE_SHARED_THREAD_SQL,
            args: vec![
                text(host_workspace_id),
                text(thread_id),
                text(invited_workspace_id),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }
}

pub(crate) async fn list_shared_threads_by_invited<Host: CentralStore>(
    store: &Host,
    invited_workspace_id: &WorkspaceId,
    host_filter: Option<&WorkspaceId>,
    after: Option<&SharedThreadCursor>,
    limit_plus_one: u16,
) -> Result<Vec<SharedThreadInvitationView>, StoreFailure> {
    collect_active_shared_threads(
        store,
        LIST_SHARED_THREADS_BY_INVITED_SQL,
        LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL,
        invited_workspace_id,
        host_filter,
        after,
        limit_plus_one,
    )
    .await
}

pub(crate) async fn list_shared_threads_by_host<Host: CentralStore>(
    store: &Host,
    host_workspace_id: &WorkspaceId,
    invited_filter: Option<&WorkspaceId>,
    after: Option<&SharedThreadCursor>,
    limit_plus_one: u16,
) -> Result<Vec<SharedThreadInvitationView>, StoreFailure> {
    collect_active_shared_threads(
        store,
        LIST_SHARED_THREADS_BY_HOST_SQL,
        LIST_SHARED_THREADS_BY_HOST_AFTER_SQL,
        host_workspace_id,
        invited_filter,
        after,
        limit_plus_one,
    )
    .await
}

async fn collect_active_shared_threads<Host: CentralStore>(
    store: &Host,
    first_page_sql: &'static str,
    after_page_sql: &'static str,
    primary_workspace_id: &WorkspaceId,
    peer_filter: Option<&WorkspaceId>,
    after: Option<&SharedThreadCursor>,
    limit_plus_one: u16,
) -> Result<Vec<SharedThreadInvitationView>, StoreFailure> {
    let target = usize::from(limit_plus_one);
    let batch_limit = i64::from(limit_plus_one)
        .try_into()
        .map_err(|_| corrupt("workspace_shared_threads.limit"))?;
    let mut cursor = after.cloned();
    let mut active = Vec::new();
    loop {
        let statement = match &cursor {
            None => Statement {
                sql: first_page_sql,
                args: vec![
                    text(primary_workspace_id),
                    optional_text(peer_filter.map(WorkspaceId::as_str)),
                    SqlValue::Integer(batch_limit),
                ],
            },
            Some(after_cursor) => Statement {
                sql: after_page_sql,
                args: vec![
                    text(primary_workspace_id),
                    optional_text(peer_filter.map(WorkspaceId::as_str)),
                    text(&after_cursor.thread_id),
                    text(&after_cursor.host_workspace_id),
                    text(&after_cursor.invited_workspace_id),
                    SqlValue::Integer(batch_limit),
                ],
            },
        };
        let rows = store.read(statement).await?;
        let raw_len = rows.rows.len();
        let mut last_cursor = None;
        for row in &rows.rows {
            let invitation = decode_shared_thread_view(&rows, row)?;
            let collaboration_view = decode_collaboration_view(&rows, row)?;
            let record = WorkspaceCollaborationRecord::try_from(collaboration_view)
                .map_err(|_| corrupt("workspace_collaborations.invariants"))?;
            if !record.pair().contains(invitation.host_workspace_id())
                || !record.pair().contains(invitation.invited_workspace_id())
            {
                return Err(corrupt("workspace_shared_threads.collaboration_id"));
            }
            last_cursor = Some(SharedThreadCursor {
                thread_id: invitation.thread_id().clone(),
                host_workspace_id: invitation.host_workspace_id().clone(),
                invited_workspace_id: invitation.invited_workspace_id().clone(),
            });
            if record.state() == WorkspaceCollaborationState::Active {
                active.push(invitation);
                if active.len() >= target {
                    return Ok(active);
                }
            }
        }
        if raw_len < target {
            break;
        }
        let Some(next_cursor) = last_cursor else {
            break;
        };
        cursor = Some(next_cursor);
    }
    Ok(active)
}

pub(crate) async fn read_session_home_workspace<Host: CentralStore>(
    store: &Host,
    session: &SessionRef,
) -> Result<Option<WorkspaceId>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_SESSION_HOME_WORKSPACE_SQL,
            args: vec![text(&session.machine_id), text(session.session_id.as_str())],
        })
        .await?;
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    let workspace_id = parse_field(
        string(&rows, row, "workspace_id")?,
        "actor_machine_sessions.workspace_id",
    )?;
    Ok(Some(workspace_id))
}

pub(crate) async fn read_machine_workspace_allowance<Host: CentralStore>(
    store: &Host,
    machine_id: &MachineId,
    workspace_id: &WorkspaceId,
) -> Result<MachineWorkspaceAllowance, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_MACHINE_ALLOWANCE_STATE_SQL,
            args: vec![text(machine_id), text(workspace_id)],
        })
        .await?;
    let Some(row) = rows.rows.first() else {
        return Ok(MachineWorkspaceAllowance::Withdrawn);
    };
    match string(&rows, row, "state")? {
        "active" => Ok(MachineWorkspaceAllowance::Active),
        "withdrawn" => Ok(MachineWorkspaceAllowance::Withdrawn),
        _ => Err(corrupt("login_machine_allowances.state")),
    }
}

fn decode_optional_collaboration(
    rows: &ReadOutcome,
) -> Result<Option<WorkspaceCollaborationRecord>, StoreFailure> {
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    let view = decode_collaboration_view(rows, row)?;
    let record = WorkspaceCollaborationRecord::try_from(view)
        .map_err(|_| corrupt("workspace_collaborations.invariants"))?;
    Ok(Some(record))
}

fn decode_collaboration_view(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<WorkspaceCollaborationView, StoreFailure> {
    let raw_state = string(rows, row, "state")?;
    let state = WorkspaceCollaborationState::from_stored(raw_state)
        .ok_or_else(|| corrupt("workspace_collaborations.state"))?;
    let parts = WorkspaceCollaborationViewParts {
        collaboration_id: parse_field(
            string(rows, row, "collaboration_id")?,
            "workspace_collaborations.collaboration_id",
        )?,
        workspace_a_id: parse_field(
            string(rows, row, "workspace_a_id")?,
            "workspace_collaborations.workspace_a_id",
        )?,
        workspace_b_id: parse_field(
            string(rows, row, "workspace_b_id")?,
            "workspace_collaborations.workspace_b_id",
        )?,
        state,
        proposed_by_workspace_id: parse_field(
            required_nullable_string(
                rows,
                row,
                "proposed_by_workspace_id",
                "workspace_collaborations.proposed_by_workspace_id",
            )?,
            "workspace_collaborations.proposed_by_workspace_id",
        )?,
        proposed_by_person_id: parse_field(
            required_nullable_string(
                rows,
                row,
                "proposed_by_person_id",
                "workspace_collaborations.proposed_by_person_id",
            )?,
            "workspace_collaborations.proposed_by_person_id",
        )?,
        accepted_by_workspace_id: optional_parsed(
            rows,
            row,
            "accepted_by_workspace_id",
            "workspace_collaborations.accepted_by_workspace_id",
        )?,
        accepted_by_person_id: optional_parsed(
            rows,
            row,
            "accepted_by_person_id",
            "workspace_collaborations.accepted_by_person_id",
        )?,
        accepted_at: optional_parsed(
            rows,
            row,
            "accepted_at",
            "workspace_collaborations.accepted_at",
        )?,
        revoked_by_workspace_id: optional_parsed(
            rows,
            row,
            "revoked_by_workspace_id",
            "workspace_collaborations.revoked_by_workspace_id",
        )?,
        revoked_by_person_id: optional_parsed(
            rows,
            row,
            "revoked_by_person_id",
            "workspace_collaborations.revoked_by_person_id",
        )?,
        revoked_at: optional_parsed(
            rows,
            row,
            "revoked_at",
            "workspace_collaborations.revoked_at",
        )?,
        created_at: parse_field(
            string(rows, row, "created_at")?,
            "workspace_collaborations.created_at",
        )?,
        updated_at: parse_field(
            string(rows, row, "updated_at")?,
            "workspace_collaborations.updated_at",
        )?,
    };
    WorkspaceCollaborationView::try_from(parts)
        .map_err(|_| corrupt("workspace_collaborations.invariants"))
}

fn decode_shared_thread_view(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<SharedThreadInvitationView, StoreFailure> {
    let parts = SharedThreadInvitationViewParts {
        host_workspace_id: parse_field(
            string(rows, row, "host_workspace_id")?,
            "workspace_shared_threads.host_workspace_id",
        )?,
        thread_id: parse_field(
            string(rows, row, "thread_id")?,
            "workspace_shared_threads.thread_id",
        )?,
        invited_workspace_id: parse_field(
            string(rows, row, "invited_workspace_id")?,
            "workspace_shared_threads.invited_workspace_id",
        )?,
        collaboration_id: parse_field(
            string(rows, row, "collaboration_id")?,
            "workspace_shared_threads.collaboration_id",
        )?,
        invited_by_person_id: parse_field(
            string(rows, row, "invited_by_person_id")?,
            "workspace_shared_threads.invited_by_person_id",
        )?,
        invited_at: parse_field(
            string(rows, row, "invited_at")?,
            "workspace_shared_threads.invited_at",
        )?,
    };
    SharedThreadInvitationView::try_from(parts)
        .map_err(|_| corrupt("workspace_shared_threads.invariants"))
}

fn optional_text(value: Option<&str>) -> SqlValue {
    match value {
        Some(text_value) => SqlValue::Text(text_value.to_owned()),
        None => SqlValue::Null,
    }
}

fn optional_timestamp(value: Option<Timestamp>) -> SqlValue {
    match value {
        Some(timestamp) => SqlValue::Text(format_utc_millis(timestamp)),
        None => SqlValue::Null,
    }
}

fn required_nullable_string<'a>(
    rows: &'a ReadOutcome,
    row: &'a [SqlValue],
    name: &str,
    field: &'static str,
) -> Result<&'a str, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Text(value) => Ok(value.as_str()),
        _ => Err(corrupt(field)),
    }
}

fn optional_parsed<T: std::str::FromStr>(
    rows: &ReadOutcome,
    row: &[SqlValue],
    name: &str,
    field: &'static str,
) -> Result<Option<T>, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(value) => parse_field(value, field).map(Some),
        _ => Err(corrupt(field)),
    }
}

fn parse_field<T: std::str::FromStr>(value: &str, field: &'static str) -> Result<T, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "workspace_collaboration_store_test.rs"]
mod tests;
