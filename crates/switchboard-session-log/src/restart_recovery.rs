//! Restart repair (R40): every turn, item and approval wait left open is closed by one
//! "interrupted" event before any reader is served.
//!
//! Each history is repaired in one forced transaction, so a kill during repair leaves that
//! history either wholly repaired or untouched, and the next start repairs only what is still
//! open. A history with nothing open gets no event.
//!
//! Each piece closes in a savepoint of its own (T-0076). A piece that cannot be read stays
//! exactly as it is stored, so a Router that can read it closes it on its next start; the
//! report names it. Trouble with the file itself still ends the start.

use std::collections::BTreeSet;

use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteRow};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, Item, ItemBody, ToolState, UserBody,
};

use crate::{
    SessionLogCodec, SessionLogEventId, SessionLogEventPayload, SessionLogFault, SessionLogKey,
    SessionLogStoreError,
    body_blobs::{BodySweepReport, sweep_bodies},
    draft_journal::{DraftText, item_draft_texts},
    event_codec::WaitCloseState,
    schema::DraftPart,
    session_log_commit::{MemberWriter, NewSessionLogEvent, SaveScope, SessionLogEventContext},
    session_log_probe::SessionLogFaultPoint,
    session_rows::{reported_row_id, stored_count, stored_event},
};

#[path = "repaired_turns.rs"]
mod repaired_turns;
#[path = "restart_claims.rs"]
mod restart_claims;
#[path = "restart_pause.rs"]
mod restart_pause;
pub use repaired_turns::RepairedTurn;
#[cfg(test)]
pub(crate) use restart_claims::RECOVER_CLAIMS_SQL;

/// One stored row a start left as it was because it cannot be read or closed. It names the row
/// and never quotes what the row holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadableLogRow {
    /// `None` when the row no longer leads to a session.
    pub session: Option<SessionLogKey>,
    pub table: &'static str,
    pub row_id: String,
    pub reason: &'static str,
}

/// What one repair closed, and what it had to leave.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionLogRepairReport {
    pub histories: u64,
    pub items: u64,
    pub turns: u64,
    pub waits: u64,
    /// Sessions whose waiting prompts were paused by this restart (D35).
    pub paused_sessions: u64,
    /// Claimed prompts whose own events cannot be read, so nobody learns whether they were sent.
    /// Each is also named in `unreadable`.
    pub unreadable_claims: u64,
    pub bodies: BodySweepReport,
    pub unreadable: Vec<UnreadableLogRow>,
    /// Sessions whose waiting prompts could not be paused. Until a later start pauses them, no
    /// turn may begin there, or a prompt of the earlier run would run by itself.
    pub unpaused_sessions: BTreeSet<SessionLogKey>,
    /// Every open turn closed by this repair, in history and turn order. A turn that is still
    /// open is in `unreadable` and never here.
    pub closed_turns: Vec<RepairedTurn>,
}

impl SessionLogRepairReport {
    #[must_use]
    pub const fn closed_anything(&self) -> bool {
        self.items > 0 || self.turns > 0 || self.waits > 0
    }

    /// Notes a row the repair leaves as it is; trouble with the file comes back as the error.
    fn leave(
        &mut self,
        session: Option<&SessionLogKey>,
        table: &'static str,
        row_id: String,
        error: SessionLogStoreError,
    ) -> Result<(), SessionLogStoreError> {
        match error.fault() {
            SessionLogFault::File => Err(error),
            SessionLogFault::Row => {
                self.unreadable.push(UnreadableLogRow {
                    session: session.cloned(),
                    table,
                    row_id,
                    reason: error.safe_log_detail(),
                });
                Ok(())
            }
        }
    }
}

/// Closes every open turn, item and approval wait, one history per forced save.
pub(crate) async fn repair_open_work(
    mut scope: SaveScope<'_>,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let histories = sqlx::query(
        "SELECT open_work.history_id, headers.session_key FROM ( \
           SELECT history_id FROM session_turns WHERE turn_state = 'open' \
           UNION SELECT history_id FROM session_items WHERE item_state = 'open' \
           UNION SELECT history_id FROM approval_waits WHERE local_state = 'open') AS open_work \
         LEFT JOIN session_histories AS histories ON histories.history_id = open_work.history_id \
         LEFT JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
         ORDER BY open_work.history_id",
    )
    .fetch_all(&mut *scope.connection)
    .await?;
    let mut report = SessionLogRepairReport::default();
    for row in &histories {
        let session = session_of(row);
        let repaired = match row.try_get::<&str, _>("history_id") {
            Ok(history_id) => repair_history(&mut scope, session.as_ref(), history_id, at_ms).await,
            Err(error) => Err(error.into()),
        };
        match repaired {
            Ok(closed) => {
                report.histories = report
                    .histories
                    .saturating_add(u64::from(closed.closed_anything()));
                report.items = report.items.saturating_add(closed.items);
                report.turns = report.turns.saturating_add(closed.turns);
                report.waits = report.waits.saturating_add(closed.waits);
                report.unreadable.extend(closed.unreadable);
                report.closed_turns.extend(closed.closed_turns);
            }
            Err(error) => report.leave(
                session.as_ref(),
                "session_histories",
                reported_row_id(row, "history_id"),
                error,
            )?,
        }
    }
    restart_claims::recover_uncertain_prompts(&mut scope, at_ms, &mut report).await?;
    restart_pause::pause_waiting_prompts(&mut scope, at_ms, &mut report).await?;
    report.bodies = sweep_body_store(&mut scope, at_ms).await?;
    Ok(report)
}

/// The session a report's row leads to, when its header is there and can be read.
fn session_of(row: &SqliteRow) -> Option<SessionLogKey> {
    row.try_get::<Option<String>, _>("session_key")
        .ok()
        .flatten()
        .map(SessionLogKey::new)
}

/// R78's startup sweep, in one forced save.
async fn sweep_body_store(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
) -> Result<BodySweepReport, SessionLogStoreError> {
    while crate::session_attachments::sweep_expired(scope.connection, at_ms).await? == 64 {}
    let mut transaction = scope.connection.begin_with("BEGIN IMMEDIATE").await?;
    let report = sweep_bodies(&mut transaction, at_ms).await?;
    transaction.commit().await?;
    Ok(report)
}

/// The number the history's next event takes. A stored number below one already used is
/// refused: another event would land on it.
async fn next_event_number(
    connection: &mut SqliteConnection,
    history_id: &str,
) -> Result<u64, SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT newest_event_number, \
                (SELECT MAX(event_number) FROM session_events WHERE history_id = ?1) AS last_saved \
         FROM session_histories WHERE history_id = ?1",
    )
    .bind(history_id)
    .fetch_one(connection)
    .await?;
    let newest = stored_count(row.try_get("newest_event_number")?, "newest_event_number")?;
    let last_saved = row.try_get::<Option<i64>, _>("last_saved")?.unwrap_or(0);
    if stored_count(last_saved, "event_number")? > newest {
        return Err(SessionLogStoreError::InvalidRow("newest_event_number"));
    }
    Ok(newest.saturating_add(1))
}

/// Appends one event the repair itself makes; `request_id` is empty when no request caused it.
async fn append_repair_event(
    writer: &mut MemberWriter<'_>,
    history_id: &str,
    number: u64,
    request_id: String,
    payload: SessionLogEventPayload,
) -> Result<(), SessionLogStoreError> {
    let event = NewSessionLogEvent {
        event_id: SessionLogEventId::mint(writer.ids, writer.at_ms),
        request_id,
        payload,
        context: SessionLogEventContext::default(),
    };
    writer
        .append_one(history_id, number, &event)
        .await?
        .map_err(|_refused| SessionLogStoreError::InvalidRow("repair event refused"))
}

async fn move_newest_event_number(
    connection: &mut SqliteConnection,
    history_id: &str,
    newest: u64,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    sqlx::query(
        "UPDATE session_histories SET newest_event_number = ?, updated_at = ? WHERE history_id = ?",
    )
    .bind(i64::try_from(newest).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
    .bind(at_ms)
    .bind(history_id)
    .execute(connection)
    .await?;
    Ok(())
}

async fn repair_history(
    scope: &mut SaveScope<'_>,
    session: Option<&SessionLogKey>,
    history_id: &str,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let mut transaction = scope.connection.begin_with("BEGIN IMMEDIATE").await?;
    #[cfg(feature = "test-support")]
    let probe = scope.probe;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairBegun);
    let mut number = next_event_number(&mut transaction, history_id).await?;
    let mut report = SessionLogRepairReport::default();
    let mut writer = MemberWriter {
        codec: scope.codec,
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe,
    };
    for piece in [OpenPiece::Wait, OpenPiece::Item, OpenPiece::Turn] {
        let rows = sqlx::query(piece.query())
            .bind(history_id)
            .fetch_all(&mut *writer.connection)
            .await?;
        for row in &rows {
            sqlx::query("SAVEPOINT repair_piece")
                .execute(&mut *writer.connection)
                .await?;
            match close_piece(&mut writer, scope.codec, piece, history_id, number, row).await {
                Ok(()) => {
                    number = number.saturating_add(1);
                    let closed = piece.count(&mut report);
                    *closed = closed.saturating_add(1);
                    if matches!(piece, OpenPiece::Turn) {
                        report
                            .closed_turns
                            .extend(repaired_turns::repaired_turn(session, history_id, row));
                    }
                    #[cfg(feature = "test-support")]
                    crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairEventInserted);
                }
                Err(kept) => {
                    report.leave(session, kept.table, kept.row_id, kept.error)?;
                    sqlx::query("ROLLBACK TO repair_piece")
                        .execute(&mut *writer.connection)
                        .await?;
                }
            }
            sqlx::query("RELEASE repair_piece")
                .execute(&mut *writer.connection)
                .await?;
        }
    }
    if report.closed_anything() {
        move_newest_event_number(
            &mut transaction,
            history_id,
            number.saturating_sub(1),
            at_ms,
        )
        .await?;
    }
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairBeforeCommit);
    transaction.commit().await?;
    scope.hit(SessionLogFaultPoint::RepairAfterCommit);
    Ok(report)
}

/// A piece that could not be closed, by the row that stopped it.
struct KeptPiece {
    table: &'static str,
    row_id: String,
    error: SessionLogStoreError,
}

/// Closes the piece in `row` with one event at `number`.
async fn close_piece(
    writer: &mut MemberWriter<'_>,
    codec: &SessionLogCodec,
    piece: OpenPiece,
    history_id: &str,
    number: u64,
    row: &SqliteRow,
) -> Result<(), KeptPiece> {
    let kept = |error| KeptPiece {
        table: piece.table(),
        row_id: reported_row_id(row, "row_id"),
        error,
    };
    let payload = match piece {
        OpenPiece::Wait => interrupted_wait(row).map_err(kept)?,
        OpenPiece::Turn => interrupted_turn(row).map_err(kept)?,
        OpenPiece::Item => {
            let item = open_item(codec, row).map_err(kept)?;
            let drafts = item_draft_texts(writer.connection, history_id, item.id.as_str())
                .await
                .map_err(|failure| match failure.draft_row_id {
                    Some(row_id) => KeptPiece {
                        table: "session_drafts",
                        row_id,
                        error: failure.error,
                    },
                    None => kept(failure.error),
                })?;
            SessionLogEventPayload::ItemInterrupted {
                item: with_saved_text(item, &drafts),
            }
        }
    };
    append_repair_event(writer, history_id, number, String::new(), payload)
        .await
        .map_err(kept)
}

/// The kinds of work a stopped Router leaves open, in the order a repair closes them.
#[derive(Clone, Copy)]
enum OpenPiece {
    Wait,
    Item,
    Turn,
}

impl OpenPiece {
    const fn table(self) -> &'static str {
        match self {
            Self::Wait => "approval_waits",
            Self::Item => "session_items",
            Self::Turn => "session_turns",
        }
    }

    /// The history's open rows of this kind. An item whose saved event is gone still comes
    /// back, so it is reported and never passed over in silence.
    const fn query(self) -> &'static str {
        match self {
            Self::Wait => {
                "SELECT wait_row_id AS row_id, private_ref, turn_id, item_id FROM approval_waits \
                 WHERE history_id = ? AND local_state = 'open' ORDER BY wait_row_id"
            }
            Self::Item => {
                "SELECT events.format_version, events.encoding, events.event_kind, \
                        events.request_id, events.body, events.event_id, \
                        items.item_row_id AS row_id, items.item_id \
                 FROM session_items AS items \
                 LEFT JOIN session_events AS events ON events.event_id = items.latest_event_id \
                 WHERE items.history_id = ? AND items.item_state = 'open' \
                 ORDER BY items.place, items.item_id"
            }
            Self::Turn => {
                "SELECT turn_row_id AS row_id, turn_id, started_event_id, agent_turn_id, created_at \
                 FROM session_turns \
                 WHERE history_id = ? AND turn_state = 'open' ORDER BY turn_row_id"
            }
        }
    }

    const fn count(self, report: &mut SessionLogRepairReport) -> &mut u64 {
        match self {
            Self::Wait => &mut report.waits,
            Self::Item => &mut report.items,
            Self::Turn => &mut report.turns,
        }
    }
}

/// The close names the same turn and item its open named (R49).
fn interrupted_wait(row: &SqliteRow) -> Result<SessionLogEventPayload, SessionLogStoreError> {
    Ok(SessionLogEventPayload::ApprovalWaitClosed {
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
    })
}

fn interrupted_turn(row: &SqliteRow) -> Result<SessionLogEventPayload, SessionLogStoreError> {
    Ok(SessionLogEventPayload::TurnInterrupted {
        turn_id: row
            .try_get::<&str, _>("turn_id")?
            .parse()
            .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?,
    })
}

/// The open item as its latest event saved it. An event about another item would close that one
/// instead, so it is this row's fault.
fn open_item(codec: &SessionLogCodec, row: &SqliteRow) -> Result<Item, SessionLogStoreError> {
    if row.try_get::<Option<&str>, _>("event_id")?.is_none() {
        return Err(SessionLogStoreError::InvalidRow("missing item event"));
    }
    let item = stored_event(codec, row, 0)?.payload.item().cloned().ok_or(
        SessionLogStoreError::InvalidRow("open item without an item event"),
    )?;
    if item.id.as_str() != row.try_get::<&str, _>("item_id")? {
        return Err(SessionLogStoreError::InvalidRow("item_id"));
    }
    Ok(item)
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
