//! The search index derived from finished items (R36, D31, D43).

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{
    AssistantBody, FileChangeKind, Item, ItemBody, ToolAction, ToolState, UserBody,
};
use workspace_ids::WorkspaceId;

use crate::{
    SessionLogIdMint, SessionLogStoreError,
    schema::{SearchSpeaker, decode_kind},
};

/// The searchable words of an item's latest confirmed revision, and whose words they are.
/// Only what the person typed, the agent's replies and what a finished tool was asked to do;
/// never thinking, a tool's output, notices, settings, plans or a running tool.
#[must_use]
pub fn searchable_words(item: &Item) -> Option<(SearchSpeaker, String)> {
    match &item.body {
        ItemBody::User {
            body: UserBody::Message { text, .. },
        } => nonempty(SearchSpeaker::Person, text.text().to_owned()),
        ItemBody::Assistant {
            body: AssistantBody::Message { text },
            ..
        } => nonempty(SearchSpeaker::Agent, text.text().to_owned()),
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => match call.state {
            ToolState::Completed { .. } | ToolState::Failed { .. } | ToolState::Declined { .. } => {
                nonempty(SearchSpeaker::ToolRequest, tool_request_words(call))
            }
            ToolState::Pending | ToolState::Running { .. } => None,
        },
        ItemBody::Assistant {
            body:
                AssistantBody::Thinking { .. }
                | AssistantBody::Plan { .. }
                | AssistantBody::Other { .. },
            ..
        }
        | ItemBody::Session { .. } => None,
    }
}

fn nonempty(speaker: SearchSpeaker, words: String) -> Option<(SearchSpeaker, String)> {
    (!words.trim().is_empty()).then_some((speaker, words))
}

fn tool_request_words(call: &switchboard_session_payloads::ToolCall) -> String {
    let mut words: Vec<String> = Vec::new();
    if let Some(title) = &call.title {
        words.push(title.text().to_owned());
    }
    match &call.action {
        ToolAction::NotReported | ToolAction::Other { .. } => {}
        ToolAction::Shell { command, folder } => {
            words.push(command.text().to_owned());
            words.extend(folder.iter().map(|folder| folder.text().to_owned()));
        }
        ToolAction::FileChange { changes, .. } => {
            for change in changes {
                words.push(change.path.text().to_owned());
                if let FileChangeKind::Moved { from } = &change.change {
                    words.push(from.clone());
                }
            }
        }
        ToolAction::FileRead { path, .. } => words.push(path.clone()),
        ToolAction::Search { query, .. } => words.push(query.clone()),
        ToolAction::Fetch { url } => words.push(url.clone()),
        ToolAction::SubAgent { description, .. } => words.extend(description.iter().cloned()),
    }
    words.extend(
        call.locations
            .iter()
            .map(|location| location.path.text().to_owned()),
    );
    words.join("\n")
}

/// Replaces an item's search entry inside the caller's save: the old entry is removed and the
/// new one, if the revision has searchable words, is added in the same transaction.
pub(crate) async fn replace_search_entry(
    connection: &mut SqliteConnection,
    ids: &SessionLogIdMint,
    at_ms: i64,
    history_id: &str,
    item_id: &str,
    entry: Option<(SearchSpeaker, &str, &str)>,
) -> Result<(), SessionLogStoreError> {
    remove_search_entry(connection, history_id, item_id).await?;
    let Some((speaker, words, event_id)) = entry else {
        return Ok(());
    };
    let index_rowid = sqlx::query("INSERT INTO session_search_index (words) VALUES (?)")
        .bind(words)
        .execute(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?
        .last_insert_rowid();
    sqlx::query(
        "INSERT INTO session_search_entries \
         (search_entry_id, index_rowid, history_id, item_id, event_id, speaker, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ids.mint_text(at_ms))
    .bind(index_rowid)
    .bind(history_id)
    .bind(item_id)
    .bind(event_id)
    .bind(speaker.as_stored())
    .bind(at_ms)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(())
}

pub(crate) async fn remove_search_entry(
    connection: &mut SqliteConnection,
    history_id: &str,
    item_id: &str,
) -> Result<(), SessionLogStoreError> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT index_rowid FROM session_search_entries WHERE history_id = ? AND item_id = ?",
    )
    .bind(history_id)
    .bind(item_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    if let Some(index_rowid) = existing {
        sqlx::query("DELETE FROM session_search_index WHERE rowid = ?")
            .bind(index_rowid)
            .execute(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        sqlx::query("DELETE FROM session_search_entries WHERE index_rowid = ?")
            .bind(index_rowid)
            .execute(&mut *connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
    }
    Ok(())
}

/// Removes every search entry of a history, in the save that replaces it.
pub(crate) async fn remove_history_entries(
    connection: &mut SqliteConnection,
    history_id: &str,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(
        "DELETE FROM session_search_index WHERE rowid IN \
         (SELECT index_rowid FROM session_search_entries WHERE history_id = ?)",
    )
    .bind(history_id)
    .execute(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    sqlx::query("DELETE FROM session_search_entries WHERE history_id = ?")
        .bind(history_id)
        .execute(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(())
}

/// Which sessions a search caller may read (D43).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchReadScope {
    /// The owner on this Mac: every session, local-only ones included.
    ThisMachine,
    /// A remote reader: only sessions bound to one of these workspaces. A local-only session
    /// and a session in any other workspace are never returned, and nothing hints they exist.
    Workspaces(Vec<WorkspaceId>),
    /// The verified local owner: sessions bound to no workspace, and sessions bound to one of
    /// these workspaces (the owner's own ticket grants). Loopback never reaches another
    /// workspace's sessions (D43).
    LocalOnlyAndWorkspaces(Vec<WorkspaceId>),
}

/// One search hit: where the words are, whose they were, the saved event they came from and
/// the item's fixed place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub session_key: String,
    pub history_id: String,
    pub item_id: String,
    pub event_id: String,
    pub speaker: SearchSpeaker,
    /// The number of the saved event whose body the words came from.
    pub event_number: u64,
    /// The item's fixed place.
    pub place: u64,
    /// A short stretch of the matched words around the first match.
    pub snippet: String,
}

/// The longest snippet a hit carries, in tokens either side of the match.
const SNIPPET_TOKENS: i64 = 12;

pub(crate) async fn search(
    connection: &mut SqliteConnection,
    query: &str,
    scope: &SearchReadScope,
    limit: u32,
) -> Result<Vec<SearchHit>, SessionLogStoreError> {
    let Some(match_expression) = match_expression(query) else {
        return Ok(Vec::new());
    };
    let workspace_list = |workspaces: &[WorkspaceId]| {
        serde_json::to_string(
            &workspaces
                .iter()
                .map(WorkspaceId::as_str)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| SessionLogStoreError::InvalidRow("search workspace scope"))
    };
    let (all_sessions, local_only, workspaces) = match scope {
        SearchReadScope::ThisMachine => (1_i64, 0_i64, String::from("[]")),
        SearchReadScope::Workspaces(workspaces) => (0, 0, workspace_list(workspaces)?),
        SearchReadScope::LocalOnlyAndWorkspaces(workspaces) => (0, 1, workspace_list(workspaces)?),
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT headers.session_key, entries.history_id, entries.item_id, entries.event_id, entries.speaker, \
                events.event_number, items.place, \
                snippet(session_search_index, 0, '', '', '…', {SNIPPET_TOKENS}) \
         FROM session_search_index \
         JOIN session_search_entries AS entries ON entries.index_rowid = session_search_index.rowid \
         JOIN session_histories AS histories ON histories.history_id = entries.history_id \
         JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
         JOIN session_events AS events ON events.event_id = entries.event_id \
         JOIN session_items AS items \
           ON items.history_id = entries.history_id AND items.item_id = entries.item_id \
         WHERE session_search_index MATCH ? \
           AND histories.replaced = 0 \
           AND (? = 1 \
                OR (? = 1 AND headers.workspace_id IS NULL) \
                OR headers.workspace_id IN (SELECT value FROM json_each(?))) \
         ORDER BY session_search_index.rank, entries.event_id \
         LIMIT ?"
    )))
    .bind(match_expression)
    .bind(all_sessions)
    .bind(local_only)
    .bind(workspaces)
    .bind(i64::from(limit))
    .fetch_all(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    rows.into_iter()
        .map(|row| {
            Ok(SearchHit {
                session_key: row.try_get(0)?,
                history_id: row.try_get(1)?,
                item_id: row.try_get(2)?,
                event_id: row.try_get(3)?,
                speaker: decode_kind(row.try_get::<&str, _>(4)?)?,
                event_number: crate::session_rows::stored_count(row.try_get(5)?, "event_number")?,
                place: crate::session_rows::stored_count(row.try_get(6)?, "place")?,
                snippet: row.try_get(7)?,
            })
        })
        .collect()
}

/// Every word of the caller's query as a quoted FTS5 term, so no query text is read as
/// FTS5 syntax. All terms must appear.
fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

#[cfg(test)]
#[path = "search_index_test.rs"]
mod tests;
