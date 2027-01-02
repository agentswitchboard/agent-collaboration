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
use std::collections::{BTreeSet, BinaryHeap};
use workspace_ids::{MachineId, PersonId, SessionRef, WorkspaceId};

// Keep each equality prefix and the tuple range visible to the SQLite planner.
macro_rules! readable_sessions_sql {
    ($index:literal,$machine:literal,$position:literal) => {
        concat!(
            "SELECT s.central_session_id,s.current_machine_id,s.current_agent_session_id,s.attachment_generation,s.workspace_id,s.agent_program,s.title,s.working_folder,s.summary,s.session_state,s.closed_at,s.registered_at,s.settled_at \
             FROM actor_machine_sessions AS s INDEXED BY ", $index, " \
             JOIN directory_workspaces AS w ON w.workspace_id=s.workspace_id AND w.state='active' \
             WHERE s.is_ephemeral = 0 AND s.workspace_id = ? \
             AND EXISTS (SELECT 1 FROM workspace_members AS m WHERE m.workspace_id=s.workspace_id AND m.person_id=? AND m.state='active') \
             AND EXISTS (SELECT 1 FROM login_machine_allowances AS a WHERE a.machine_id=s.current_machine_id AND a.workspace_id=s.workspace_id AND a.state='active') \
             AND (?='' OR (s.title IS NOT NULL AND s.title LIKE ? ESCAPE '\\')) \
             ", $machine,
            $position,
            "ORDER BY s.registered_at DESC, s.central_session_id DESC LIMIT ?"
        )
    };
}

fn session_sql(machine: bool, after: bool) -> &'static str {
    match (machine, after) {
        (false, false) => {
            readable_sessions_sql!("actor_machine_sessions_by_workspace_registered", "", "")
        }
        (false, true) => readable_sessions_sql!(
            "actor_machine_sessions_by_workspace_registered",
            "",
            "AND (s.registered_at,s.central_session_id) < (?,?) "
        ),
        (true, false) => readable_sessions_sql!(
            "actor_machine_sessions_by_workspace_machine_registered",
            "AND s.current_machine_id=? ",
            ""
        ),
        (true, true) => readable_sessions_sql!(
            "actor_machine_sessions_by_workspace_machine_registered",
            "AND s.current_machine_id=? ",
            "AND (s.registered_at,s.central_session_id) < (?,?) "
        ),
    }
}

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
    let filter = query
        .title_contains
        .map_or_else(String::new, |title| like_contains_pattern(title.as_str()));
    let wanted = usize::from(query.read_limit);
    let mut sessions = Vec::new();
    let mut skipped = SkippedStoredRows::default();
    let mut pages = Vec::new();
    let mut newest = BinaryHeap::new();
    let start = query.after.map(|cursor| {
        (
            cursor.registered_at.as_str(),
            cursor.central_session_id.as_str(),
        )
    });
    for workspace in query.readable_workspaces {
        let page = WorkspacePage::read(host, &query, workspace, &filter, start).await?;
        if let Some(head) = page.head_key(pages.len())? {
            newest.push(head);
            pages.push(page);
        }
    }
    // Compare raw storage keys first. A corrupt prefetched row beyond the
    // merged page boundary must not count as a skip on this page.
    while let Some((at, id, index)) = newest.pop() {
        let page = pages
            .get_mut(index)
            .ok_or_else(|| corrupt("actor_machine_sessions.page_cursor"))?;
        let row = page
            .rows
            .rows
            .pop()
            .ok_or_else(|| corrupt("actor_machine_sessions.page_cursor"))?;
        if let Some(session) = skipped.readable(&id, decode_row(&page.rows, &row))? {
            sessions.push(session);
            if sessions.len() == wanted {
                break;
            }
        }
        if page.rows.rows.is_empty() && page.full {
            *page = WorkspacePage::read(host, &query, page.workspace, &filter, Some((&at, &id)))
                .await?;
        }
        if let Some(head) = page.head_key(index)? {
            newest.push(head);
        }
    }
    Ok((sessions, skipped))
}

struct WorkspacePage<'a> {
    workspace: &'a WorkspaceId,
    rows: ReadOutcome,
    full: bool,
}

impl<'a> WorkspacePage<'a> {
    async fn read(
        host: &impl CentralStore,
        query: &PersonSessionQuery<'_>,
        workspace: &'a WorkspaceId,
        filter: &str,
        after: Option<(&str, &str)>,
    ) -> Result<Self, StoreFailure> {
        let mut args = vec![
            text(workspace),
            text(query.person),
            text(filter),
            text(filter),
        ];
        if let Some(machine) = query.target_machine_id {
            args.push(text(machine));
        }
        if let Some((registered, id)) = after {
            args.extend([text(registered), text(id)]);
        }
        let limit = SafeInteger::new(i64::from(query.read_limit))
            .map_err(|_| corrupt("actor_machine_sessions.page_limit"))?;
        args.push(SqlValue::Integer(limit));
        let mut rows = host
            .read(Statement {
                sql: session_sql(query.target_machine_id.is_some(), after.is_some()),
                args,
            })
            .await?;
        rows.rows.reverse();
        let full = rows.rows.len() == usize::from(query.read_limit);
        Ok(Self {
            workspace,
            rows,
            full,
        })
    }

    fn head_key(&self, index: usize) -> Result<Option<(String, String, usize)>, StoreFailure> {
        self.rows
            .rows
            .last()
            .map(|row| {
                Ok((
                    string(&self.rows, row, "registered_at")?.to_owned(),
                    string(&self.rows, row, "central_session_id")?.to_owned(),
                    index,
                ))
            })
            .transpose()
    }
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
    let registered_at = time(
        field("registered_at")?,
        "actor_machine_sessions.registered_at",
    )?;
    let closed_at = optional("closed_at")?
        .map(|value| time(value, "actor_machine_sessions.closed_at"))
        .transpose()?;
    if closed_at
        .as_ref()
        .is_some_and(|at| at.as_str() < registered_at.as_str())
    {
        return Err(corrupt("actor_machine_sessions.closed_at"));
    }
    let session_state = match (field("session_state")?, closed_at.is_some()) {
        ("active", false) | ("closed", true) => PersonSessionState::Active,
        ("detached", _) => PersonSessionState::Detached,
        ("ended", false) => PersonSessionState::Ended,
        _ => return Err(corrupt("actor_machine_sessions.session_state")),
    };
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
        working_folder: optional("working_folder")?
            .map(|value| parse(value, "actor_machine_sessions.working_folder"))
            .transpose()?,
        summary: optional("summary")?
            .map(|value| parse(value, "actor_machine_sessions.summary"))
            .transpose()?,
        closed_at,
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
