//! Portable SQL storage for Workspace bots, their internal sessions, and bot approvals.
//! The approval ledger owns provenance and the bot subtype holds the action details.
use central_storage::{GuardedStatement, ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::{
    CentralStore,
    guarded_statements::{exact, text},
    stored_values::{column, format_utc_millis, string},
    workspace_decode_error::corrupt,
};
use std::collections::BTreeSet;
use workspace_ids::{
    ActorIdentityId, ApprovalRequestId, BotSessionId, MachineId, PersonId, WorkspaceBotId,
    WorkspaceId,
};
use workspace_model::Timestamp;
use workspace_model::workspace_bot_wire::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalProvenanceViewParts,
    BotApprovalState, BotInternalSessionState, BotInternalSessionView, BotInternalSessionViewParts,
    WorkspaceBotHarnessKind, WorkspaceBotState, WorkspaceBotView, WorkspaceBotViewParts,
};

pub(crate) const INSERT_ACTOR_IDENTITY_BOT_SQL: &str =
    include_str!("workspace_bot_sql/insert_actor_identity_bot.sql");
pub(crate) const INSERT_WORKSPACE_BOT_SQL: &str =
    include_str!("workspace_bot_sql/insert_workspace_bot.sql");
pub(crate) const SELECT_WORKSPACE_BOT_BY_ID_SQL: &str =
    include_str!("workspace_bot_sql/select_workspace_bot_by_id.sql");
pub(crate) const UPDATE_WORKSPACE_BOT_REVOKE_SQL: &str =
    include_str!("workspace_bot_sql/update_workspace_bot_revoke.sql");
pub(crate) const LIST_WORKSPACE_BOTS_SQL: &str =
    include_str!("workspace_bot_sql/list_workspace_bots.sql");
pub(crate) const INSERT_BOT_INTERNAL_SESSION_SQL: &str =
    include_str!("workspace_bot_sql/insert_bot_internal_session.sql");
pub(crate) const SELECT_BOT_INTERNAL_SESSION_BY_ID_SQL: &str =
    include_str!("workspace_bot_sql/select_bot_internal_session_by_id.sql");
pub(crate) const UPDATE_BOT_INTERNAL_SESSION_END_SQL: &str =
    include_str!("workspace_bot_sql/update_bot_internal_session_end.sql");
pub(crate) const LIST_BOT_INTERNAL_SESSIONS_SQL: &str =
    include_str!("workspace_bot_sql/list_bot_internal_sessions.sql");
pub(crate) const INSERT_BOT_APPROVAL_PROVENANCE_SQL: &str =
    include_str!("workspace_bot_sql/insert_bot_approval_provenance.sql");
pub(crate) const INSERT_BOT_APPROVAL_REQUEST_SQL: &str =
    include_str!("workspace_bot_sql/insert_bot_approval_request.sql");
pub(crate) const LIST_BOT_APPROVAL_REQUESTS_SQL: &str =
    include_str!("workspace_bot_sql/list_bot_approval_requests.sql");

pub(crate) fn plan_insert_workspace_bot(view: &WorkspaceBotView) -> [GuardedStatement; 2] {
    let created = format_utc_millis(view.created_at());
    let updated = format_utc_millis(view.updated_at());
    [
        exact(
            INSERT_ACTOR_IDENTITY_BOT_SQL,
            vec![text(view.bot_id()), text(&created), text(&updated)],
        ),
        exact(
            INSERT_WORKSPACE_BOT_SQL,
            vec![
                text(view.bot_id()),
                text(view.workspace_id()),
                text(view.display_name().as_str()),
                text(view.harness_kind().as_str()),
                text(view.state().as_str()),
                text(view.registered_by_person_id()),
                optional_text(view.revoked_by_person_id().map(PersonId::as_str)),
                optional_timestamp(view.revoked_at()),
                text(&created),
                text(&updated),
            ],
        ),
    ]
}

pub(crate) fn plan_revoke_workspace_bot(
    next: &WorkspaceBotView,
    previous_state: WorkspaceBotState,
) -> Result<GuardedStatement, StoreFailure> {
    let revoked_by = next
        .revoked_by_person_id()
        .ok_or_else(|| corrupt("actor_workspace_bots.revoked_by_person_id"))?;
    let revoked_at = next
        .revoked_at()
        .ok_or_else(|| corrupt("actor_workspace_bots.revoked_at"))?;
    Ok(exact(
        UPDATE_WORKSPACE_BOT_REVOKE_SQL,
        vec![
            text(next.state().as_str()),
            text(revoked_by),
            text(format_utc_millis(revoked_at)),
            text(format_utc_millis(next.updated_at())),
            text(next.bot_id()),
            text(previous_state.as_str()),
        ],
    ))
}

pub(crate) async fn read_workspace_bot_by_id<Host: CentralStore>(
    store: &Host,
    bot_id: &WorkspaceBotId,
) -> Result<Option<WorkspaceBotView>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_WORKSPACE_BOT_BY_ID_SQL,
            args: vec![text(bot_id)],
        })
        .await?;
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    decode_workspace_bot_view(&rows, row).map(Some)
}

pub(crate) async fn read_workspace_bot_by_actor_id<Host: CentralStore>(
    store: &Host,
    actor_id: &ActorIdentityId,
) -> Result<Option<WorkspaceBotView>, StoreFailure> {
    let Ok(bot_id) = actor_id.as_str().parse::<WorkspaceBotId>() else {
        return Ok(None);
    };
    read_workspace_bot_by_id(store, &bot_id).await
}

pub(crate) async fn list_workspace_bots<Host: CentralStore>(
    store: &Host,
    workspace_id: Option<&WorkspaceId>,
    state: Option<WorkspaceBotState>,
    after_bot_id: Option<&WorkspaceBotId>,
    limit_plus_one: u16,
    sees: impl Fn(&WorkspaceId) -> bool,
) -> Result<Vec<WorkspaceBotView>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: LIST_WORKSPACE_BOTS_SQL,
            args: vec![
                optional_text(workspace_id.map(WorkspaceId::as_str)),
                optional_text(after_bot_id.map(WorkspaceBotId::as_str)),
            ],
        })
        .await?;
    // Decode and strictly validate EVERY candidate row in Rust before applying the optional
    // `state` filter so corrupt `bot_state` / `harness_kind` / `actor_kind` rows are never skipped.
    // Bots the caller may not see are dropped before the page is cut.
    let mut matched = Vec::new();
    for row in &rows.rows {
        let view = decode_workspace_bot_view(&rows, row)?;
        if state.is_none_or(|expected| view.state() == expected) && sees(view.workspace_id()) {
            matched.push(view);
        }
    }
    matched.truncate(usize::from(limit_plus_one));
    Ok(matched)
}

pub(crate) fn plan_insert_bot_internal_session(view: &BotInternalSessionView) -> GuardedStatement {
    exact(
        INSERT_BOT_INTERNAL_SESSION_SQL,
        vec![
            text(view.bot_session_id()),
            text(view.bot_id()),
            text(view.workspace_id()),
            text(view.state().as_str()),
            text(format_utc_millis(view.started_at())),
            optional_timestamp(view.ended_at()),
            text(format_utc_millis(view.created_at())),
            text(format_utc_millis(view.updated_at())),
        ],
    )
}

pub(crate) async fn read_bot_internal_session_by_id<Host: CentralStore>(
    store: &Host,
    bot_session_id: &BotSessionId,
) -> Result<Option<BotInternalSessionView>, StoreFailure> {
    let rows = store
        .read(Statement {
            sql: SELECT_BOT_INTERNAL_SESSION_BY_ID_SQL,
            args: vec![text(bot_session_id)],
        })
        .await?;
    let Some(row) = rows.rows.first() else {
        return Ok(None);
    };
    decode_bot_internal_session_view(&rows, row).map(Some)
}

pub(crate) fn plan_end_bot_internal_session(
    next: &BotInternalSessionView,
    previous_state: BotInternalSessionState,
) -> Result<GuardedStatement, StoreFailure> {
    let ended_at = next
        .ended_at()
        .ok_or_else(|| corrupt("workspace_bot_internal_sessions.ended_at"))?;
    Ok(exact(
        UPDATE_BOT_INTERNAL_SESSION_END_SQL,
        vec![
            text(next.state().as_str()),
            text(format_utc_millis(ended_at)),
            text(format_utc_millis(next.updated_at())),
            text(next.bot_session_id()),
            text(next.bot_id()),
            text(previous_state.as_str()),
        ],
    ))
}

pub(crate) async fn list_bot_internal_sessions<Host: CentralStore>(
    store: &Host,
    bot_id: &WorkspaceBotId,
    after_bot_session_id: Option<&BotSessionId>,
    limit_plus_one: u16,
) -> Result<Vec<BotInternalSessionView>, StoreFailure> {
    let limit = i64::from(limit_plus_one)
        .try_into()
        .map_err(|_| corrupt("workspace_bot_internal_sessions.limit"))?;
    let rows = store
        .read(Statement {
            sql: LIST_BOT_INTERNAL_SESSIONS_SQL,
            args: vec![
                text(bot_id),
                optional_text(after_bot_session_id.map(BotSessionId::as_str)),
                SqlValue::Integer(limit),
            ],
        })
        .await?;
    rows.rows
        .iter()
        .map(|row| decode_bot_internal_session_view(&rows, row))
        .collect()
}

pub(crate) fn plan_insert_bot_approval_request(
    view: &BotApprovalProvenanceView,
) -> [GuardedStatement; 2] {
    [
        exact(
            INSERT_BOT_APPROVAL_PROVENANCE_SQL,
            vec![
                text(view.approval_request_id()),
                text(view.workspace_id()),
                text(view.origin_kind().as_str()),
                text(format_utc_millis(view.created_at())),
                text(format_utc_millis(view.updated_at())),
            ],
        ),
        exact(
            INSERT_BOT_APPROVAL_REQUEST_SQL,
            vec![
                text(view.approval_request_id()),
                text(view.bot_id()),
                optional_text(view.bot_session_id().map(BotSessionId::as_str)),
                text(view.summary().as_str()),
                text(view.state().as_str()),
            ],
        ),
    ]
}

pub(crate) async fn list_bot_approval_requests<Host: CentralStore>(
    store: &Host,
    bot_id: Option<&WorkspaceBotId>,
    workspace_id: Option<&WorkspaceId>,
    after_approval_request_id: Option<&ApprovalRequestId>,
    limit_plus_one: u16,
    visible: Option<&BTreeSet<WorkspaceId>>,
) -> Result<Vec<BotApprovalProvenanceView>, StoreFailure> {
    let limit = i64::from(limit_plus_one)
        .try_into()
        .map_err(|_| corrupt("workspace_bot_approval_requests.limit"))?;
    // The bot's own workspace decides visibility, inside the query so hidden
    // approvals never shape the page.
    let visible = visible
        .map(|set| {
            serde_json::to_string(&set.iter().map(WorkspaceId::as_str).collect::<Vec<_>>())
                .map_err(|_| corrupt("actor_workspace_bots.workspace_id"))
        })
        .transpose()?;
    let rows = store
        .read(Statement {
            sql: LIST_BOT_APPROVAL_REQUESTS_SQL,
            args: vec![
                optional_text(bot_id.map(WorkspaceBotId::as_str)),
                optional_text(workspace_id.map(WorkspaceId::as_str)),
                optional_text(after_approval_request_id.map(ApprovalRequestId::as_str)),
                SqlValue::Integer(limit),
                optional_text(visible.as_deref()),
            ],
        })
        .await?;
    rows.rows
        .iter()
        .map(|row| decode_bot_approval_view(&rows, row))
        .collect()
}

fn decode_workspace_bot_view(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<WorkspaceBotView, StoreFailure> {
    if string(rows, row, "actor_kind")? != "workspace_bot" {
        return Err(corrupt("actor_identities.actor_kind"));
    }
    let harness_kind = WorkspaceBotHarnessKind::from_stored(string(rows, row, "harness_kind")?)
        .ok_or_else(|| corrupt("actor_workspace_bots.harness_kind"))?;
    let state = WorkspaceBotState::from_stored(string(rows, row, "bot_state")?)
        .ok_or_else(|| corrupt("actor_workspace_bots.bot_state"))?;
    let parts = WorkspaceBotViewParts {
        bot_id: parse_field(string(rows, row, "bot_id")?, "actor_workspace_bots.bot_id")?,
        workspace_id: parse_field(
            string(rows, row, "workspace_id")?,
            "actor_workspace_bots.workspace_id",
        )?,
        display_name: string(rows, row, "display_name")?
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("actor_workspace_bots.display_name"))?,
        harness_kind,
        state,
        registered_by_person_id: parse_field(
            string(rows, row, "registered_by_person_id")?,
            "actor_workspace_bots.registered_by_person_id",
        )?,
        revoked_by_person_id: optional_parsed(
            rows,
            row,
            "revoked_by_person_id",
            "actor_workspace_bots.revoked_by_person_id",
        )?,
        revoked_at: optional_parsed(rows, row, "revoked_at", "actor_workspace_bots.revoked_at")?,
        created_at: parse_field(
            string(rows, row, "created_at")?,
            "actor_workspace_bots.created_at",
        )?,
        updated_at: parse_field(
            string(rows, row, "updated_at")?,
            "actor_workspace_bots.updated_at",
        )?,
    };
    WorkspaceBotView::try_from(parts).map_err(|_| corrupt("actor_workspace_bots.invariants"))
}

fn decode_bot_internal_session_view(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<BotInternalSessionView, StoreFailure> {
    if string(rows, row, "bot_actor_kind")? != "workspace_bot" {
        return Err(corrupt("actor_identities.actor_kind"));
    }
    let bot_workspace_id: WorkspaceId = parse_field(
        string(rows, row, "bot_workspace_id")?,
        "actor_workspace_bots.workspace_id",
    )?;
    let session_workspace_id: WorkspaceId = parse_field(
        string(rows, row, "workspace_id")?,
        "workspace_bot_internal_sessions.workspace_id",
    )?;
    if session_workspace_id != bot_workspace_id {
        return Err(corrupt("workspace_bot_internal_sessions.workspace_id"));
    }
    let state = BotInternalSessionState::from_stored(string(rows, row, "session_state")?)
        .ok_or_else(|| corrupt("workspace_bot_internal_sessions.session_state"))?;
    let parts = BotInternalSessionViewParts {
        bot_session_id: parse_field(
            string(rows, row, "bot_session_id")?,
            "workspace_bot_internal_sessions.bot_session_id",
        )?,
        bot_id: parse_field(
            string(rows, row, "bot_id")?,
            "workspace_bot_internal_sessions.bot_id",
        )?,
        workspace_id: session_workspace_id,
        state,
        started_at: parse_field(
            string(rows, row, "started_at")?,
            "workspace_bot_internal_sessions.started_at",
        )?,
        ended_at: optional_parsed(
            rows,
            row,
            "ended_at",
            "workspace_bot_internal_sessions.ended_at",
        )?,
        created_at: parse_field(
            string(rows, row, "created_at")?,
            "workspace_bot_internal_sessions.created_at",
        )?,
        updated_at: parse_field(
            string(rows, row, "updated_at")?,
            "workspace_bot_internal_sessions.updated_at",
        )?,
    };
    BotInternalSessionView::try_from(parts)
        .map_err(|_| corrupt("workspace_bot_internal_sessions.invariants"))
}

fn decode_bot_approval_view(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<BotApprovalProvenanceView, StoreFailure> {
    if string(rows, row, "bot_actor_kind")? != "workspace_bot" {
        return Err(corrupt("actor_identities.actor_kind"));
    }
    let bot_workspace_id: WorkspaceId = parse_field(
        string(rows, row, "bot_workspace_id")?,
        "actor_workspace_bots.workspace_id",
    )?;
    let origin_kind = ApprovalOriginKind::from_stored(string(rows, row, "origin_kind")?)
        .ok_or_else(|| corrupt("approval_requests.origin_kind"))?;
    if origin_kind != ApprovalOriginKind::WorkspaceBot {
        return Err(corrupt("approval_requests.origin_kind"));
    }
    let machine_id: Option<MachineId> =
        optional_parsed(rows, row, "machine_id", "approval_requests.machine_id")?;
    if machine_id.is_some() {
        return Err(corrupt("approval_requests.machine_id"));
    }
    let state = BotApprovalState::from_stored(string(rows, row, "state")?)
        .ok_or_else(|| corrupt("workspace_bot_approval_requests.state"))?;
    let bot_id: WorkspaceBotId = parse_field(
        string(rows, row, "bot_id")?,
        "workspace_bot_approval_requests.bot_id",
    )?;
    let workspace_id: WorkspaceId = parse_field(
        string(rows, row, "workspace_id")?,
        "approval_requests.workspace_id",
    )?;
    if workspace_id != bot_workspace_id {
        return Err(corrupt("approval_requests.workspace_id"));
    }
    let bot_session_id: Option<BotSessionId> = optional_parsed(
        rows,
        row,
        "bot_session_id",
        "workspace_bot_approval_requests.bot_session_id",
    )?;
    if let Some(ref expected_sid) = bot_session_id {
        let joined_sid: Option<BotSessionId> = optional_parsed(
            rows,
            row,
            "joined_session_id",
            "workspace_bot_internal_sessions.bot_session_id",
        )?;
        let joined_bot_id: Option<WorkspaceBotId> = optional_parsed(
            rows,
            row,
            "joined_session_bot_id",
            "workspace_bot_internal_sessions.bot_id",
        )?;
        let joined_ws: Option<WorkspaceId> = optional_parsed(
            rows,
            row,
            "joined_session_workspace_id",
            "workspace_bot_internal_sessions.workspace_id",
        )?;
        if joined_sid.as_ref() != Some(expected_sid)
            || joined_bot_id.as_ref() != Some(&bot_id)
            || joined_ws.as_ref() != Some(&workspace_id)
        {
            return Err(corrupt("workspace_bot_approval_requests.bot_session_id"));
        }
    }
    let parts = BotApprovalProvenanceViewParts {
        approval_request_id: parse_field(
            string(rows, row, "approval_request_id")?,
            "workspace_bot_approval_requests.approval_request_id",
        )?,
        bot_id,
        bot_session_id,
        origin_kind,
        workspace_id,
        machine_id,
        summary: string(rows, row, "summary")?
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("workspace_bot_approval_requests.summary"))?,
        state,
        created_at: parse_field(
            string(rows, row, "created_at")?,
            "approval_requests.created_at",
        )?,
        updated_at: parse_field(
            string(rows, row, "updated_at")?,
            "approval_requests.updated_at",
        )?,
    };
    BotApprovalProvenanceView::try_from(parts)
        .map_err(|_| corrupt("workspace_bot_approval_requests.invariants"))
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
#[path = "workspace_bot_store_test.rs"]
mod tests;
