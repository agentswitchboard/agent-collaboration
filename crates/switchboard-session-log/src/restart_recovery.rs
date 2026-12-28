//! Restart repair (R40): every turn, item and approval wait left open is closed by one
//! "interrupted" event before any reader is served.
//!
//! Each history is repaired in one forced transaction, so a kill during repair leaves that
//! history either wholly repaired or untouched, and the next start repairs only what is still
//! open. A history with nothing open gets no event.

use sqlx::Row;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, Item, ItemBody, ToolState, UserBody,
};

use crate::{
    SessionLogEventId, SessionLogEventPayload, SessionLogKey, SessionLogStoreError,
    body_blobs::{BodySweepReport, sweep_bodies},
    command_events::{CommandEvent, QueuePauseReason},
    draft_journal::{DraftText, item_draft_texts},
    event_codec::WaitCloseState,
    schema::DraftPart,
    session_log_commit::{MemberWriter, NewSessionLogEvent, SaveScope, SessionLogEventContext},
    session_log_probe::SessionLogFaultPoint,
    session_rows::stored_count,
};

/// One open turn closed by startup repair (R40, T-0286).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairedTurn {
    pub session: SessionLogKey,
    pub turn_id: switchboard_session_payloads::TurnId,
    /// Millisecond timestamp from the turn's `TurnStarted` event so a clean stop, crash
    /// repair, and normal turn end derive the same deterministic notice request id.
    pub started_at_ms: i64,
}

/// What one repair closed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionLogRepairReport {
    pub histories: u64,
    pub items: u64,
    pub turns: u64,
    pub waits: u64,
    /// Sessions whose waiting prompts were paused by this restart (D35).
    pub paused_sessions: u64,
    pub unreadable_claims: u64,
    pub bodies: BodySweepReport,
    /// Every open turn closed by this repair, in history and turn order.
    pub closed_turns: Vec<RepairedTurn>,
}

impl SessionLogRepairReport {
    #[must_use]
    pub const fn closed_anything(&self) -> bool {
        self.items > 0 || self.turns > 0 || self.waits > 0
    }
}

/// Closes every open turn, item and approval wait, one history per forced save.
pub(crate) async fn repair_open_work(
    mut scope: SaveScope<'_>,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let histories: Vec<String> = sqlx::query_scalar(
        "SELECT history_id FROM session_turns WHERE turn_state = 'open' \
         UNION SELECT history_id FROM session_items WHERE item_state = 'open' \
         UNION SELECT history_id FROM approval_waits WHERE local_state = 'open' \
         ORDER BY 1",
    )
    .fetch_all(&mut *scope.connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let mut report = SessionLogRepairReport::default();
    for history_id in histories {
        let closed = repair_history(&mut scope, &history_id, at_ms).await?;
        report.histories = report.histories.saturating_add(1);
        report.items = report.items.saturating_add(closed.items);
        report.turns = report.turns.saturating_add(closed.turns);
        report.waits = report.waits.saturating_add(closed.waits);
        report.closed_turns.extend(closed.closed_turns);
    }
    report.unreadable_claims = recover_uncertain_prompts(&mut scope, at_ms).await?;
    report.paused_sessions = pause_waiting_prompts(&mut scope, at_ms).await?;
    report.bodies = sweep_body_store(&mut scope, at_ms).await?;
    Ok(report)
}

pub(crate) const RECOVER_CLAIMS_SQL: &str = "SELECT r.session_log_id, r.request_id FROM session_command_receipts r
        JOIN session_headers h ON h.session_log_id=r.session_log_id AND h.current_history_id=r.history_id
        WHERE r.receipt_state='claimed' AND NOT EXISTS
        (SELECT 1 FROM session_waiting_prompts w WHERE w.session_log_id=r.session_log_id AND w.request_id=r.request_id)";

/// A claimed immediate command has no queue position. Repair only claims whose
/// opening receipt queued a prompt and that have no recovery event yet.
async fn recover_uncertain_prompts(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
) -> Result<u64, SessionLogStoreError> {
    let mut unreadable = 0_u64;
    let rows = sqlx::query(RECOVER_CLAIMS_SQL)
        .fetch_all(&mut *scope.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    for row in rows {
        let session: String = row.get(0);
        let id: String = row.get(1);
        match crate::command_projection::queued_order(scope.connection, &session, &id).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                // No original queue receipt and no waiting entry. No caller
                // can retry or take back these bytes after an uncertain send.
                crate::session_attachments::release_claim(scope.connection, &session, &id).await?;
                continue;
            }
            Err(SessionLogStoreError::Decode(_) | SessionLogStoreError::InvalidRow(_)) => {
                unreadable = unreadable.saturating_add(1);
                continue;
            }
            Err(error) => return Err(error),
        }
        match crate::command_projection::claim_was_held(scope.connection, &session, &id).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(SessionLogStoreError::Decode(_)) => {
                unreadable = unreadable.saturating_add(1);
                continue;
            }
            Err(error) => return Err(error),
        }
        let Ok(target_request_id) = id.parse() else {
            unreadable = unreadable.saturating_add(1);
            continue;
        };
        let command = CommandEvent::EntryChanged {
            target_request_id,
            change: crate::WaitingEntryChange::Held {
                reason: switchboard_session_payloads::WaitingReason::MayHaveBeenSent,
            },
        };
        save_repair(scope, at_ms, &session, id, command).await?;
    }
    Ok(unreadable)
}

/// D35: pause runnable entries once before serving any reader.
async fn pause_waiting_prompts(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
) -> Result<u64, SessionLogStoreError> {
    let sessions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT session_log_id FROM session_waiting_prompts WHERE paused = 0 ORDER BY 1",
    )
    .fetch_all(&mut *scope.connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    for session_log_id in &sessions {
        let command = CommandEvent::QueuePaused {
            reason: QueuePauseReason::Restart,
            waiting_reason: QueuePauseReason::Restart.waiting_reason(),
        };
        save_repair(scope, at_ms, session_log_id, String::new(), command).await?;
    }
    Ok(u64::try_from(sessions.len()).unwrap_or(u64::MAX))
}

async fn save_repair(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
    session_log_id: &str,
    request_id: String,
    command: CommandEvent,
) -> Result<(), SessionLogStoreError> {
    let mut transaction = sqlx::Connection::begin_with(&mut *scope.connection, "BEGIN IMMEDIATE")
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let row = sqlx::query(
            "SELECT histories.history_id, histories.newest_event_number FROM session_headers AS headers \
             JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
             WHERE headers.session_log_id = ?",
        )
        .bind(session_log_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let history_id: String = row.get(0);
    let number = stored_count(row.get(1), "newest_event_number")?.saturating_add(1);
    let event = NewSessionLogEvent {
        event_id: SessionLogEventId::mint(scope.ids, at_ms),
        request_id,
        payload: SessionLogEventPayload::Command { command },
        context: SessionLogEventContext::default(),
    };
    let mut writer = MemberWriter {
        codec: scope.codec,
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe: scope.probe,
    };
    if writer
        .append_one(&history_id, number, &event)
        .await?
        .is_err()
    {
        return Err(SessionLogStoreError::InvalidRow(
            "restart queue repair refused",
        ));
    }
    sqlx::query(
        "UPDATE session_histories SET newest_event_number = ?, updated_at = ? WHERE history_id = ?",
    )
    .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
    .bind(at_ms)
    .bind(&history_id)
    .execute(&mut *transaction)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(scope.probe, SessionLogFaultPoint::RestartPauseBeforeCommit);
    transaction
        .commit()
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(())
}

/// R78's startup sweep, in one forced save.
async fn sweep_body_store(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
) -> Result<BodySweepReport, SessionLogStoreError> {
    while crate::session_attachments::sweep_expired(scope.connection, at_ms).await? == 64 {}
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
    history_id: &str,
    at_ms: i64,
) -> Result<SessionLogRepairReport, SessionLogStoreError> {
    let mut transaction = sqlx::Connection::begin_with(&mut *scope.connection, "BEGIN IMMEDIATE")
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    #[cfg(feature = "test-support")]
    let probe = scope.probe;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairBegun);
    let mut events = Vec::new();
    let waits = sqlx::query(
        "SELECT private_ref, turn_id, item_id FROM approval_waits \
         WHERE history_id = ? AND local_state = 'open' ORDER BY wait_row_id",
    )
    .bind(history_id)
    .fetch_all(&mut *transaction)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    for wait in &waits {
        // The close names the same turn and item its open named (R49).
        let turn_id: Option<String> = wait.get(1);
        let item_id: Option<String> = wait.get(2);
        events.push(SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: wait.get(0),
            turn_id: turn_id
                .map(|id| id.parse())
                .transpose()
                .map_err(|_| SessionLogStoreError::InvalidRow("approval wait turn_id"))?,
            item_id: item_id
                .map(|id| id.parse())
                .transpose()
                .map_err(|_| SessionLogStoreError::InvalidRow("approval wait item_id"))?,
            local_state: WaitCloseState::Interrupted,
        });
    }
    let open_items = sqlx::query(
            "SELECT items.item_id, events.format_version, events.encoding, events.event_kind, \
                    events.request_id, events.body \
             FROM session_items AS items \
             JOIN session_events AS events ON events.event_id = items.latest_event_id \
             WHERE items.history_id = ? AND items.item_state = 'open' ORDER BY items.place, items.item_id",
        )
        .bind(history_id)
        .fetch_all(&mut *transaction)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let item_count = u64::try_from(open_items.len()).unwrap_or(u64::MAX);
    for row in open_items {
        let item_id: String = row.get(0);
        let record = scope
            .codec
            .decode(row.get(1), row.get(2), row.get(3), row.get(4), row.get(5))
            .map_err(SessionLogStoreError::Decode)?;
        let item = record
            .payload
            .item()
            .cloned()
            .ok_or(SessionLogStoreError::InvalidRow(
                "open item without an item event",
            ))?;
        let drafts = item_draft_texts(&mut transaction, history_id, &item_id).await?;
        events.push(SessionLogEventPayload::ItemInterrupted {
            item: with_saved_text(item, &drafts),
        });
    }
    // The session key, `started_event_id`, and `created_at` serve only the helper turn notice:
    // never let a damaged notice column or missing header block or panic restart repair.
    let (session, session_key_problem) = match sqlx::query_scalar::<_, String>(
        "SELECT headers.session_key \
         FROM session_histories AS histories \
         JOIN session_headers AS headers ON headers.session_log_id = histories.session_log_id \
         WHERE histories.history_id = ?",
    )
    .bind(history_id)
    .fetch_optional(&mut *transaction)
    .await
    {
        Ok(Some(session_key)) => (Some(SessionLogKey::new(session_key)), None),
        Ok(None) => (None, Some("session header missing".to_owned())),
        Err(error) => (None, Some(error.to_string())),
    };
    let turns = sqlx::query(
        "SELECT turn_id, started_event_id, created_at FROM session_turns \
         WHERE history_id = ? AND turn_state = 'open' ORDER BY turn_row_id",
    )
    .bind(history_id)
    .fetch_all(&mut *transaction)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    // Collected locally and exposed in `report.closed_turns` only after this history's
    // transaction commits below.
    let mut pending_closed_turns = Vec::with_capacity(turns.len());
    for row in &turns {
        let turn_id: String = row.try_get(0).map_err(SessionLogStoreError::from_sqlx)?;
        let parsed: switchboard_session_payloads::TurnId = turn_id
            .parse()
            .map_err(|_| SessionLogStoreError::InvalidRow("turn_id"))?;
        events.push(SessionLogEventPayload::TurnInterrupted {
            turn_id: parsed.clone(),
        });
        let Some(session) = session.as_ref() else {
            tracing::warn!(
                %history_id,
                turn_id = %parsed.as_str(),
                reason = session_key_problem.as_deref().unwrap_or("unknown"),
                "skipping repaired turn notice: session key could not be read"
            );
            continue;
        };
        let started_event_id: String = match row.try_get(1) {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(
                    %history_id,
                    turn_id = %parsed.as_str(),
                    %error,
                    "skipping repaired turn notice: started_event_id could not be read"
                );
                continue;
            }
        };
        let created_at: i64 = match row.try_get(2) {
            Ok(timestamp) => timestamp,
            Err(error) => {
                tracing::warn!(
                    %history_id,
                    turn_id = %parsed.as_str(),
                    %error,
                    "skipping repaired turn notice: created_at could not be read"
                );
                continue;
            }
        };
        let started_at_ms = uuid_v7_timestamp_ms(&started_event_id).unwrap_or(created_at);
        pending_closed_turns.push(RepairedTurn {
            session: session.clone(),
            turn_id: parsed,
            started_at_ms,
        });
    }
    let newest: i64 = sqlx::query_scalar(
        "SELECT newest_event_number FROM session_histories WHERE history_id = ?",
    )
    .bind(history_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let mut number = stored_count(newest, "newest_event_number")?;
    let mut writer = MemberWriter {
        codec: scope.codec,
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe,
    };
    for payload in events {
        number = number.saturating_add(1);
        let event = NewSessionLogEvent {
            event_id: SessionLogEventId::mint(scope.ids, at_ms),
            request_id: String::new(),
            payload,
            context: SessionLogEventContext::default(),
        };
        if writer
            .append_one(history_id, number, &event)
            .await?
            .is_err()
        {
            return Err(SessionLogStoreError::InvalidRow("repair event refused"));
        }
        #[cfg(feature = "test-support")]
        crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairEventInserted);
    }
    sqlx::query(
        "UPDATE session_histories SET newest_event_number = ?, updated_at = ? WHERE history_id = ?",
    )
    .bind(i64::try_from(number).map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?)
    .bind(at_ms)
    .bind(history_id)
    .execute(&mut *transaction)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(probe, SessionLogFaultPoint::RepairBeforeCommit);
    transaction
        .commit()
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    scope.hit(SessionLogFaultPoint::RepairAfterCommit);
    Ok(SessionLogRepairReport {
        histories: 1,
        items: item_count,
        turns: u64::try_from(turns.len()).unwrap_or(u64::MAX),
        waits: u64::try_from(waits.len()).unwrap_or(u64::MAX),
        closed_turns: pending_closed_turns,
        ..SessionLogRepairReport::default()
    })
}

fn uuid_v7_timestamp_ms(event_id: &str) -> Option<i64> {
    let parsed = uuid::Uuid::try_parse(event_id).ok()?;
    let timestamp = parsed.get_timestamp()?;
    let (secs, nanos) = timestamp.to_unix();
    let millis = secs
        .checked_mul(1_000)?
        .checked_add(u64::from(nanos / 1_000_000))?;
    i64::try_from(millis).ok()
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
