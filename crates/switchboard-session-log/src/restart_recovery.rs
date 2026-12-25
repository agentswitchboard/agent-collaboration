//! Restart recovery keeps one forced transaction per history. Each readable piece
//! closes exactly once. An unreadable piece stays intact for a later reader.

use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteRow};
use std::collections::BTreeSet;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, Item, ItemBody, ToolState, UserBody,
};

use crate::{
    SessionLogCodec, SessionLogEventId, SessionLogEventPayload, SessionLogFault, SessionLogKey,
    SessionLogStoreError,
    body_blobs::{BodySweepReport, sweep_bodies},
    command_events::{CommandEvent, QueuePauseReason},
    draft_journal::{DraftText, item_draft_texts_for_repair},
    event_codec::WaitCloseState,
    schema::DraftPart,
    session_log_commit::{MemberWriter, NewSessionLogEvent, SaveScope, SessionLogEventContext},
    session_log_probe::SessionLogFaultPoint,
    session_rows::stored_count,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadableLogRow {
    /// A missing header may leave no session address.
    pub session: Option<SessionLogKey>,
    pub table: &'static str,
    pub row_id: String,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionLogRepairReport {
    pub histories: u64,
    pub items: u64,
    pub turns: u64,
    pub waits: u64,
    pub paused_sessions: u64,
    pub bodies: BodySweepReport,
    pub unreadable: Vec<UnreadableLogRow>,
    pub damaged_sessions: BTreeSet<SessionLogKey>,
}

impl SessionLogRepairReport {
    #[must_use]
    pub const fn closed_anything(&self) -> bool {
        self.items > 0 || self.turns > 0 || self.waits > 0
    }

    fn damage(
        &mut self,
        session: Option<SessionLogKey>,
        table: &'static str,
        row_id: String,
        error: SessionLogStoreError,
    ) -> Result<(), SessionLogStoreError> {
        if error.fault() == SessionLogFault::FileFault {
            return Err(error);
        }
        if let Some(key) = &session {
            self.damaged_sessions.insert(key.clone());
        }
        self.unreadable.push(UnreadableLogRow {
            session,
            table,
            row_id,
            reason: error.row_reason(),
        });
        Ok(())
    }
}

pub(crate) async fn repair_open_work(
    mut scope: SaveScope<'_>,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let histories = sqlx::query(
        "WITH work AS (
          SELECT history_id FROM session_turns WHERE turn_state = 'open'
          UNION SELECT history_id FROM session_items WHERE item_state = 'open'
          UNION SELECT history_id FROM approval_waits WHERE local_state = 'open')
         SELECT work.history_id, headers.session_key FROM work
         LEFT JOIN session_histories AS histories ON histories.history_id = work.history_id
         LEFT JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id
         ORDER BY work.history_id",
    )
    .fetch_all(&mut *scope.connection)
    .await?;
    let mut report = SessionLogRepairReport::default();
    for row in histories {
        let key = row
            .try_get::<String, _>("session_key")
            .ok()
            .map(SessionLogKey::new);
        let id = row.try_get::<String, _>("history_id");
        let (Some(session), Ok(history_id)) = (&key, &id) else {
            report.damage(
                key,
                "session_histories",
                id.unwrap_or_default(),
                SessionLogStoreError::InvalidRow("missing session or history"),
            )?;
            continue;
        };
        match repair_history(&mut scope, session, history_id, at_ms).await {
            Ok(mut closed) => {
                report.histories += 1;
                report.items += closed.items;
                report.turns += closed.turns;
                report.waits += closed.waits;
                report.unreadable.append(&mut closed.unreadable);
            }
            Err(error) => report.damage(key, "session_histories", history_id.clone(), error)?,
        }
    }
    pause_waiting_prompts(&mut scope, at_ms, &mut report).await?;
    report.bodies = sweep_body_store(&mut scope, at_ms).await?;
    Ok(report)
}

async fn pause_waiting_prompts(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
    report: &mut SessionLogRepairReport,
) -> Result<(), SessionLogStoreError> {
    let sessions = sqlx::query(
        "SELECT DISTINCT waiting.session_log_id,headers.session_key
        FROM session_waiting_prompts AS waiting LEFT JOIN session_headers AS headers
          ON headers.session_log_id=waiting.session_log_id WHERE waiting.paused=0 ORDER BY 1",
    )
    .fetch_all(&mut *scope.connection)
    .await?;
    for row in sessions {
        let session = row
            .try_get::<String, _>("session_key")
            .ok()
            .map(SessionLogKey::new);
        if session
            .as_ref()
            .is_some_and(|key| report.damaged_sessions.contains(key))
        {
            continue;
        }
        let id = row.try_get::<String, _>("session_log_id");
        let (Some(key), Ok(log_id)) = (&session, &id) else {
            report.damage(
                session,
                "session_headers",
                id.unwrap_or_default(),
                SessionLogStoreError::InvalidRow("missing session header"),
            )?;
            continue;
        };
        let mut invalid = false;
        for waiting in crate::command_store::waiting_rows(scope.connection, key).await? {
            if let Err(error) = crate::command_store::waiting_entry(scope.codec, &waiting) {
                report.damage(
                    Some(key.clone()),
                    "session_waiting_prompts",
                    waiting.try_get("waiting_row_id").unwrap_or_default(),
                    error,
                )?;
                invalid = true;
            }
        }
        if invalid {
            continue;
        }
        match pause_session(scope, log_id, at_ms).await {
            Ok(()) => report.paused_sessions += 1,
            Err(error) => report.damage(session, "session_headers", log_id.clone(), error)?,
        }
    }
    Ok(())
}

async fn pause_session(
    scope: &mut SaveScope<'_>,
    log_id: &str,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    let mut transaction = scope.connection.begin_with("BEGIN IMMEDIATE").await?;
    let row = sqlx::query(
        "SELECT histories.history_id, histories.newest_event_number, histories.next_item_place
        FROM session_headers AS headers JOIN session_histories AS histories
        ON histories.history_id=headers.current_history_id AND histories.session_log_id=headers.session_log_id
        WHERE headers.session_log_id = ?",
    )
    .bind(log_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionLogStoreError::InvalidRow("missing current history"))?;
    let history_id: &str = row.try_get("history_id")?;
    let number = history_number(&row)?.saturating_add(1);
    let mut writer = MemberWriter {
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe: scope.probe,
    };
    append_repair(
        &mut writer,
        history_id,
        number,
        SessionLogEventPayload::Command {
            command: CommandEvent::QueuePaused {
                reason: QueuePauseReason::Restart,
            },
        },
    )
    .await?;
    move_head(&mut transaction, history_id, number, at_ms).await?;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(scope.probe, SessionLogFaultPoint::RestartPauseBeforeCommit);
    transaction.commit().await?;
    Ok(())
}

fn history_number(row: &SqliteRow) -> Result<u64, SessionLogStoreError> {
    if row.try_get::<i64, _>("next_item_place")? < 1 {
        return Err(SessionLogStoreError::InvalidRow("next_item_place"));
    }
    stored_count(row.try_get("newest_event_number")?, "newest_event_number")
}

async fn move_head(
    connection: &mut SqliteConnection,
    history_id: &str,
    number: u64,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(
        "UPDATE session_histories SET newest_event_number = ?, updated_at = ? WHERE history_id = ?",
    )
    .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
    .bind(at_ms)
    .bind(history_id)
    .execute(connection)
    .await?;
    Ok(())
}

async fn append_repair(
    writer: &mut MemberWriter<'_>,
    history_id: &str,
    number: u64,
    payload: SessionLogEventPayload,
) -> Result<(), SessionLogStoreError> {
    let event = NewSessionLogEvent {
        event_id: SessionLogEventId::mint(writer.ids, writer.at_ms),
        request_id: String::new(),
        payload,
        context: SessionLogEventContext::default(),
    };
    writer
        .append_one(history_id, number, &event)
        .await?
        .map_err(|_| SessionLogStoreError::InvalidRow("repair event refused"))
}

/// R78's startup sweep, in one forced save.
async fn sweep_body_store(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
) -> Result<BodySweepReport, SessionLogStoreError> {
    let mut transaction = sqlx::Connection::begin_with(&mut *scope.connection, "BEGIN IMMEDIATE")
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let report = sweep_bodies(&mut transaction, at_ms).await?;
    transaction
        .commit()
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(report)
}

async fn repair_history(
    scope: &mut SaveScope<'_>,
    session: &SessionLogKey,
    history_id: &str,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let mut transaction = scope.connection.begin_with("BEGIN IMMEDIATE").await?;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(scope.probe, SessionLogFaultPoint::RepairBegun);
    let head = sqlx::query(
        "SELECT newest_event_number,next_item_place,
        (SELECT MAX(event_number) FROM session_events WHERE history_id=?) AS last_used
        FROM session_histories WHERE history_id=?",
    )
    .bind(history_id)
    .bind(history_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionLogStoreError::InvalidRow("missing history"))?;
    let newest = history_number(&head)?;

    if let Some(last) = head.try_get::<Option<i64>, _>("last_used")?
        && stored_count(last, "event_number")? > newest
    {
        return Err(SessionLogStoreError::InvalidRow(
            "event number already used",
        ));
    }
    let mut number = newest;
    let mut report = SessionLogRepairReport::default();
    let mut writer = MemberWriter {
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe: scope.probe,
    };
    for kind in [Piece::Wait, Piece::Item, Piece::Turn] {
        let rows = sqlx::query(kind.query())
            .bind(history_id)
            .fetch_all(&mut *writer.connection)
            .await?;
        for row in rows {
            if number == i64::MAX.unsigned_abs() {
                return Err(SessionLogStoreError::InvalidRow("event number exhausted"));
            }
            sqlx::query("SAVEPOINT repair_piece")
                .execute(&mut *writer.connection)
                .await?;
            let mut draft_id = None;
            let result = async {
                let payload = kind
                    .payload(
                        &row,
                        writer.connection,
                        scope.codec,
                        history_id,
                        &mut draft_id,
                    )
                    .await?;
                append_repair(&mut writer, history_id, number.saturating_add(1), payload).await
            }
            .await;
            match result {
                Ok(()) => {
                    number += 1;
                    match kind {
                        Piece::Wait => report.waits += 1,
                        Piece::Item => report.items += 1,
                        Piece::Turn => report.turns += 1,
                    }
                    #[cfg(feature = "test-support")]
                    crate::session_log_probe::hit(
                        scope.probe,
                        SessionLogFaultPoint::RepairEventInserted,
                    );
                }
                Err(error) if error.fault() == SessionLogFault::RowFault => {
                    sqlx::query("ROLLBACK TO repair_piece")
                        .execute(&mut *writer.connection)
                        .await?;
                    let (table, row_id) = match draft_id {
                        Some(id) => ("session_drafts", id),
                        None => (kind.table(), row.try_get("row_id").unwrap_or_default()),
                    };
                    report.unreadable.push(UnreadableLogRow {
                        session: Some(session.clone()),
                        table,
                        row_id,
                        reason: error.row_reason(),
                    });
                }
                Err(error) => return Err(error),
            }
            sqlx::query("RELEASE repair_piece")
                .execute(&mut *writer.connection)
                .await?;
        }
    }
    if number != newest {
        move_head(&mut transaction, history_id, number, at_ms).await?;
    }
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(scope.probe, SessionLogFaultPoint::RepairBeforeCommit);
    transaction.commit().await?;
    scope.hit(SessionLogFaultPoint::RepairAfterCommit);
    Ok(report)
}

#[derive(Clone, Copy)]
enum Piece {
    Wait,
    Item,
    Turn,
}
impl Piece {
    fn table(self) -> &'static str {
        match self {
            Self::Wait => "approval_waits",
            Self::Turn => "session_turns",
            Self::Item => "session_items",
        }
    }

    fn query(self) -> &'static str {
        match self {
            Self::Wait => "SELECT wait_row_id AS row_id, private_ref, turn_id, item_id FROM approval_waits
                WHERE history_id=? AND local_state='open' ORDER BY wait_row_id",
            Self::Turn => "SELECT turn_row_id AS row_id, turn_id FROM session_turns
                WHERE history_id=? AND turn_state='open' ORDER BY turn_row_id",
            Self::Item => "SELECT items.item_row_id AS row_id, items.item_id, items.place, items.turn_id,
                events.event_id, events.format_version, events.encoding, events.event_kind,
                events.request_id, events.body
                FROM session_items AS items LEFT JOIN session_events AS events ON events.event_id=items.latest_event_id
                    AND events.history_id=items.history_id AND events.item_id=items.item_id
                WHERE items.history_id=? AND items.item_state='open' ORDER BY items.place,items.item_id",
        }
    }

    async fn payload(
        self,
        row: &SqliteRow,
        connection: &mut SqliteConnection,
        codec: &SessionLogCodec,
        history_id: &str,
        draft_id: &mut Option<String>,
    ) -> Result<SessionLogEventPayload, SessionLogStoreError> {
        Ok(match self {
            Self::Wait => SessionLogEventPayload::ApprovalWaitClosed {
                private_ref: row.try_get("private_ref")?,
                turn_id: row
                    .try_get::<Option<&str>, _>("turn_id")?
                    .map(str::parse)
                    .transpose()
                    .map_err(|_| SessionLogStoreError::InvalidRow("approval wait turn_id"))?,
                item_id: row
                    .try_get::<Option<&str>, _>("item_id")?
                    .map(str::parse)
                    .transpose()
                    .map_err(|_| SessionLogStoreError::InvalidRow("approval wait item_id"))?,
                local_state: WaitCloseState::Interrupted,
            },
            Self::Turn => SessionLogEventPayload::TurnInterrupted {
                turn_id: row
                    .try_get::<&str, _>("turn_id")?
                    .parse()
                    .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?,
            },
            Self::Item => {
                if row.try_get::<Option<&str>, _>("event_id")?.is_none() {
                    return Err(SessionLogStoreError::InvalidRow("missing item event"));
                }
                let item = crate::pinned_reads::decoded_item(codec, row)?;
                if item.order.get() != stored_count(row.try_get("place")?, "place")?
                    || item.turn.as_ref().map(|id| id.as_str())
                        != row.try_get::<Option<&str>, _>("turn_id")?
                {
                    return Err(SessionLogStoreError::InvalidRow("item link"));
                }
                let drafts =
                    item_draft_texts_for_repair(connection, history_id, item.id.as_str(), draft_id)
                        .await?;
                SessionLogEventPayload::ItemInterrupted {
                    item: with_saved_text(item, &drafts),
                }
            }
        })
    }
}

/// The item as it reads after a restart: its last saved draft text in place of its body's
/// text so far, still marked cut with its full size when the draft was cut (R32, R46). Text
/// sent live after that save is lost.
#[must_use]
pub fn with_saved_text(mut item: Item, drafts: &[DraftText]) -> Item {
    for draft in drafts {
        let text = saved_bounded_text(draft);
        match (&mut item.body, draft.part) {
            (
                ItemBody::User {
                    body: UserBody::Message { text: current, .. },
                },
                DraftPart::Text,
            )
            | (
                ItemBody::Assistant {
                    body:
                        AssistantBody::Message { text: current }
                        | AssistantBody::Thinking { text: current },
                    ..
                },
                DraftPart::Text,
            ) => *current = text,
            (
                ItemBody::Assistant {
                    body: AssistantBody::ToolCall { call },
                    ..
                },
                DraftPart::ToolOutput,
            ) => {
                if matches!(call.state, ToolState::Pending | ToolState::Running { .. }) {
                    call.state = ToolState::Running {
                        output_so_far: Some(text),
                    };
                }
            }
            _ => {}
        }
    }
    item
}

/// A saved draft's text as the item carries it. The journal's reader already refused any row
/// whose full size is below the bytes it kept, so a cut draft always makes a cut text.
fn saved_bounded_text(draft: &DraftText) -> BoundedText {
    match draft.full_bytes {
        Some(full_bytes) => BoundedText::cut(draft.text.clone(), DecimalCount::from(full_bytes))
            .unwrap_or_else(|_| BoundedText::whole(draft.text.clone())),
        None => BoundedText::whole(draft.text.clone()),
    }
}

#[cfg(test)]
#[path = "restart_recovery_test.rs"]
mod tests;
