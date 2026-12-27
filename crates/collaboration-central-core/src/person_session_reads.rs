//! The rows of a person's session list (`sessions/DEL-22`, R57).
//!
//! A session is listed only when all of these hold in the store being read:
//! its workspace is one the caller decided the person may read sessions in
//! (an active membership whose role grants `ReadSessions`), that membership is
//! still active, the workspace is active, and the session's current machine
//! holds an active allowance into the workspace. Neither an organization role
//! nor having created the session stands in for any of them. The filter is
//! applied before the page's limit, so hidden sessions never shape a page or
//! its cursor.
use central_link_protocol::person_link_rpc::{
    PersonSessionCursor, PersonSessionState, PersonSessionSummary,
};
use central_storage::{ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::{AttachmentGeneration, HarnessKind, SessionTime, SessionTitle};
use fleet_runtime_ports::{
    CentralStore, SkippedStoredRows,
    guarded_statements::text,
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use std::collections::BTreeSet;
use workspace_ids::{MachineId, PersonId, SessionRef, WorkspaceId};

// Keeping the seek predicate outside an OR lets SQLite start at the cursor on every refill.
// A person can read multiple workspaces. The workspace-first index from 0043
// would require a temporary sort before applying the global page limit.
macro_rules! readable_sessions_sql {
    ($position:literal) => {
        concat!(
            "SELECT s.central_session_id,s.current_machine_id,s.current_agent_session_id,s.attachment_generation,s.workspace_id,s.agent_program,s.title,s.session_state,s.registered_at,s.settled_at \
             FROM actor_machine_sessions AS s INDEXED BY actor_machine_sessions_by_registered \
             JOIN directory_workspaces AS w ON w.workspace_id=s.workspace_id AND w.state='active' \
             WHERE s.workspace_id IN (SELECT value FROM json_each(?)) \
             AND EXISTS (SELECT 1 FROM workspace_members AS m WHERE m.workspace_id=s.workspace_id AND m.person_id=? AND m.state='active') \
             AND EXISTS (SELECT 1 FROM login_machine_allowances AS a WHERE a.machine_id=s.current_machine_id AND a.workspace_id=s.workspace_id AND a.state='active') \
             AND (?='' OR (s.title IS NOT NULL AND s.title LIKE ? ESCAPE '\\')) \
             AND (? = '' OR s.current_machine_id = ?) ",
            $position,
            "ORDER BY s.registered_at DESC, s.central_session_id DESC LIMIT ?"
        )
    };
}

const SELECT_READABLE_SESSIONS_FIRST: &str = readable_sessions_sql!("");
const SELECT_READABLE_SESSIONS_AFTER: &str =
    readable_sessions_sql!("AND (s.registered_at, s.central_session_id) < (?, ?) ");

/// One question for a page of a person's readable sessions.
pub(crate) struct PersonSessionQuery<'query> {
    /// Workspaces where the person's active role grants `ReadSessions`.
    pub readable_workspaces: &'query BTreeSet<WorkspaceId>,
    pub person: &'query PersonId,
    pub target_machine_id: Option<&'query MachineId>,
    pub title_contains: Option<&'query SessionTitle>,
    pub after: Option<&'query PersonSessionCursor>,
    /// Rows to read: the page's limit plus one to learn whether more follow.
    pub read_limit: u16,
}

/// The readable sessions after the cursor, newest registration first.
pub(crate) async fn read_person_sessions(
    host: &impl CentralStore,
    query: PersonSessionQuery<'_>,
) -> Result<(Vec<PersonSessionSummary>, SkippedStoredRows), StoreFailure> {
    if query.readable_workspaces.is_empty() {
        return Ok((Vec::new(), SkippedStoredRows::default()));
    }
    let workspaces = serde_json::to_string(
        &query
            .readable_workspaces
            .iter()
            .map(WorkspaceId::as_str)
            .collect::<Vec<_>>(),
    )
    .map_err(|_| corrupt("workspace_members.workspace_id"))?;
    let filter = query
        .title_contains
        .map_or_else(String::new, |title| like_contains_pattern(title.as_str()));
    let mut after = query.after.map(|cursor| {
        (
            cursor.registered_at.as_str().to_owned(),
            cursor.central_session_id.as_str().to_owned(),
        )
    });
    let machine_pin = query.target_machine_id.map_or("", MachineId::as_str);
    let limit = SafeInteger::new(i64::from(query.read_limit))
        .map_err(|_| corrupt("actor_machine_sessions.page_limit"))?;
    let wanted = usize::from(query.read_limit);
    let mut sessions = Vec::new();
    let mut skipped = SkippedStoredRows::default();
    while sessions.len() < wanted {
        let mut args = vec![
            SqlValue::Text(workspaces.clone()),
            text(query.person),
            SqlValue::Text(filter.clone()),
            SqlValue::Text(filter.clone()),
            text(machine_pin),
            text(machine_pin),
        ];
        let sql = match after.take() {
            None => SELECT_READABLE_SESSIONS_FIRST,
            Some((registered_at, session_id)) => {
                args.extend([SqlValue::Text(registered_at), SqlValue::Text(session_id)]);
                SELECT_READABLE_SESSIONS_AFTER
            }
        };
        args.push(SqlValue::Integer(limit));
        let rows = host.read(Statement { sql, args }).await?;
        for row in &rows.rows {
            let id = string(&rows, row, "central_session_id")?;
            if let Some(session) = skipped.readable(id, decode_row(&rows, row))? {
                sessions.push(session);
                if sessions.len() == wanted {
                    break;
                }
            }
        }
        if rows.rows.len() < wanted || sessions.len() == wanted {
            break;
        }
        // Even a corrupt timestamp (including "") is an exact position in the store.
        let last = rows
            .rows
            .last()
            .ok_or_else(|| corrupt("actor_machine_sessions.page_cursor"))?;
        after = Some((
            string(&rows, last, "registered_at")?.to_owned(),
            string(&rows, last, "central_session_id")?.to_owned(),
        ));
    }
    Ok((sessions, skipped))
}

/// A `LIKE` pattern matching text that contains `needle`, with `\` as the
/// escape: every `\`, `%` and `_` in the needle is matched literally.
pub(crate) fn like_contains_pattern(needle: &str) -> String {
    let mut pattern = String::with_capacity(needle.len() + 2);
    pattern.push('%');
    for character in needle.chars() {
        if matches!(character, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push('%');
    pattern
}

fn decode_row(rows: &ReadOutcome, row: &[SqlValue]) -> Result<PersonSessionSummary, StoreFailure> {
    let field = |name: &str| string(rows, row, name);
    let optional = |name: &'static str| -> Result<Option<&str>, StoreFailure> {
        match column(rows, row, name)? {
            SqlValue::Null => Ok(None),
            SqlValue::Text(value) => Ok(Some(value)),
            SqlValue::Integer(_) | SqlValue::Blob(_) => Err(corrupt(name)),
        }
    };
    let time = |value: &str, name: &'static str| {
        SessionTime::try_from(value.to_owned()).map_err(|_| corrupt(name))
    };
    let session_state = match field("session_state")? {
        "active" => PersonSessionState::Active,
        "detached" => PersonSessionState::Detached,
        "ended" => PersonSessionState::Ended,
        _ => return Err(corrupt("actor_machine_sessions.session_state")),
    };
    let registered_at = time(
        field("registered_at")?,
        "actor_machine_sessions.registered_at",
    )?;
    let settled_at = optional("settled_at")?
        .map(|value| time(value, "actor_machine_sessions.settled_at"))
        .transpose()?;
    // A settlement time is present exactly when the session has ended.
    if (session_state == PersonSessionState::Ended) != settled_at.is_some() {
        return Err(corrupt("actor_machine_sessions.settled_at"));
    }
    Ok(PersonSessionSummary {
        central_session_id: parse(
            field("central_session_id")?,
            "actor_machine_sessions.central_session_id",
        )?,
        read_address: SessionRef {
            machine_id: parse(
                field("current_machine_id")?,
                "actor_machine_sessions.current_machine_id",
            )?,
            session_id: parse(
                field("current_agent_session_id")?,
                "actor_machine_sessions.current_agent_session_id",
            )?,
        },
        attachment_generation: match column(rows, row, "attachment_generation")? {
            SqlValue::Integer(generation) => AttachmentGeneration::try_from(generation.get())
                .map_err(|_| corrupt("actor_machine_sessions.attachment_generation"))?,
            SqlValue::Null | SqlValue::Text(_) | SqlValue::Blob(_) => {
                return Err(corrupt("actor_machine_sessions.attachment_generation"));
            }
        },
        workspace_id: parse(
            field("workspace_id")?,
            "actor_machine_sessions.workspace_id",
        )?,
        agent_program: match field("agent_program")? {
            "codex" => HarnessKind::Codex,
            "claude" => HarnessKind::Claude,
            "cursor" => HarnessKind::Cursor,
            "antigravity" => HarnessKind::Antigravity,
            _ => return Err(corrupt("actor_machine_sessions.agent_program")),
        },
        title: optional("title")?
            .map(|title| {
                SessionTitle::try_from(title.to_owned())
                    .map_err(|_| corrupt("actor_machine_sessions.title"))
            })
            .transpose()?,
        session_state,
        registered_at,
        settled_at,
    })
}

fn parse<Value: std::str::FromStr>(
    value: &str,
    field: &'static str,
) -> Result<Value, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}

#[cfg(test)]
#[path = "person_session_reads_test.rs"]
mod tests;
