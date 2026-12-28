//! The indexes a command's receipt events keep in the same save as the event (R71): each
//! request's standing, the waiting list, each sender's order, the Router's title and where a
//! fork came from. Each change here mirrors [`crate::waiting_list::WaitingList::apply`], so
//! the indexes always equal what the events alone rebuild.

use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{CommandReceiptState, WaitingReason, WaitingReasonKind};

use crate::{
    SessionLogEventPayload, SessionLogIdMint, SessionLogStoreError,
    command_events::{
        CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction, WaitingEntryChange,
        WaitingState,
    },
    session_log_commit::{NewSessionLogEvent, SessionLogEventRefusal},
};

/// The receipt state as stored, and back.
pub(crate) fn stored_state(state: CommandReceiptState) -> &'static str {
    match state {
        CommandReceiptState::Received => "received",
        CommandReceiptState::Queued => "queued",
        CommandReceiptState::Paused => "paused",
        CommandReceiptState::Resumed => "resumed",
        CommandReceiptState::Claimed => "claimed",
        CommandReceiptState::Placed => "placed",
        CommandReceiptState::SeenAtAgent => "seenAtAgent",
        CommandReceiptState::Ended => "ended",
        CommandReceiptState::FailedBeforeEffect => "failedBeforeEffect",
        CommandReceiptState::Refused => "refused",
        CommandReceiptState::Cancelled => "cancelled",
        CommandReceiptState::PulledBack => "pulledBack",
        CommandReceiptState::Expired => "expired",
        CommandReceiptState::Retired => "retired",
    }
}

pub(crate) fn decode_state(value: &str) -> Result<CommandReceiptState, SessionLogStoreError> {
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map_err(|_| SessionLogStoreError::InvalidRow("receipt_state"))
}

/// The session a history belongs to.
pub(crate) async fn session_of_history(
    connection: &mut SqliteConnection,
    history_id: &str,
) -> Result<String, SessionLogStoreError> {
    sqlx::query_scalar("SELECT session_log_id FROM session_histories WHERE history_id = ?")
        .bind(history_id)
        .fetch_one(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
}

async fn receipt_state(
    connection: &mut SqliteConnection,
    session_log_id: &str,
    request_id: &str,
) -> Result<Option<CommandReceiptState>, SessionLogStoreError> {
    let state: Option<String> = sqlx::query_scalar(
        "SELECT receipt_state FROM session_command_receipts WHERE session_log_id = ? AND request_id = ?",
    )
    .bind(session_log_id)
    .bind(request_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    state.as_deref().map(decode_state).transpose()
}

async fn is_waiting(
    connection: &mut SqliteConnection,
    session_log_id: &str,
    request_id: &str,
) -> Result<bool, SessionLogStoreError> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM session_waiting_prompts WHERE session_log_id = ? AND request_id = ?",
    )
    .bind(session_log_id)
    .bind(request_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(found.is_some())
}

pub(crate) const OPENING_RECEIPT_SQL: &str = "SELECT e.format_version, e.encoding, e.event_kind, e.request_id, e.body \
         FROM session_command_receipts r JOIN session_events e ON e.event_id = r.receipt_event_id \
         WHERE r.session_log_id = ? AND r.request_id = ? AND e.request_id = r.request_id";

/// A claim can also belong to an immediate command. Only an original queued
/// receipt supplies the prompt and authority needed to put it back.
pub(crate) async fn queued_order(
    connection: &mut SqliteConnection,
    session_log_id: &str,
    request_id: &str,
) -> Result<Option<u32>, SessionLogStoreError> {
    let row = sqlx::query(OPENING_RECEIPT_SQL)
        .bind(session_log_id)
        .bind(request_id)
        .fetch_optional(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?
        .ok_or(SessionLogStoreError::InvalidRow("opening receipt"))?;
    let original = crate::SessionLogCodec::production()
        .decode(row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
        .map_err(SessionLogStoreError::Decode)?;
    Ok(match original.payload {
        SessionLogEventPayload::Command {
            command:
                CommandEvent::Queued {
                    queue_order,
                    receipt:
                        CommandReceipt {
                            action: ReceiptAction::Prompt { .. },
                            ..
                        },
                    ..
                },
        } if queue_order != 0 => Some(queue_order),
        _ => None,
    })
}

// The unary plus keeps SQLite on session_events_by_request: the work follows this
// request's own events, never the later events of the session.
pub(crate) const CLAIM_WAS_HELD_SQL: &str = "SELECT e.format_version,e.encoding,e.event_kind,e.body
         FROM session_command_receipts r
         JOIN session_events claim ON claim.event_id=r.latest_event_id
         JOIN session_events e ON e.history_id=r.history_id AND e.request_id=r.request_id
         WHERE r.session_log_id=? AND r.request_id=? AND +e.event_number>claim.event_number
         AND e.event_kind='command'";

/// The claimed receipt outlives removal of an uncertain prompt. Its own hold
/// event records that recovery already returned it to the person once.
pub(crate) async fn claim_was_held(
    connection: &mut SqliteConnection,
    session: &str,
    request: &str,
) -> Result<bool, SessionLogStoreError> {
    let events = sqlx::query(CLAIM_WAS_HELD_SQL)
        .bind(session)
        .bind(request)
        .fetch_all(connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let codec = crate::SessionLogCodec::production();
    for row in events {
        let record = codec
            .decode(
                row.get(0),
                row.get(1),
                row.get(2),
                request.to_owned(),
                row.get(3),
            )
            .map_err(SessionLogStoreError::Decode)?;
        if let SessionLogEventPayload::Command {
            command:
                CommandEvent::EntryChanged {
                    target_request_id,
                    change:
                        WaitingEntryChange::Held {
                            reason: WaitingReason::MayHaveBeenSent,
                        },
                },
        } = record.payload
            && target_request_id.as_str() == request
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only a saved hand-back allows another claim after a claim (R61).
pub(crate) async fn check_command(
    connection: &mut SqliteConnection,
    history_id: &str,
    event: &NewSessionLogEvent,
    command: &CommandEvent,
    now: i64,
) -> Result<Result<(), SessionLogEventRefusal>, SessionLogStoreError> {
    let session_log_id = session_of_history(connection, history_id).await?;
    let request_id = event.request_id.as_str();
    match command {
        CommandEvent::Queued {
            state,
            waiting_reason: Some(reason),
            ..
        } if *state != WaitingState::Paused || *reason != WaitingReason::BehindHeld => {
            return Ok(Err(SessionLogEventRefusal::NotClaimable));
        }
        CommandEvent::QueuePaused {
            waiting_reason: Some(reason),
            ..
        } if reason.kind() != WaitingReasonKind::NeedsPerson => {
            return Ok(Err(SessionLogEventRefusal::NotClaimable));
        }
        CommandEvent::EntryChanged {
            change: WaitingEntryChange::Held { reason },
            ..
        } if reason.kind() == WaitingReasonKind::Passing => {
            return Ok(Err(SessionLogEventRefusal::NotClaimable));
        }
        _ => {}
    }
    if request_id.is_empty() {
        // Only a pause the Router makes itself (a restart, Central unreachable) has no request.
        return Ok(if matches!(command, CommandEvent::QueuePaused { .. }) {
            Ok(())
        } else {
            Err(SessionLogEventRefusal::RequestNotOnRecord)
        });
    }
    let state = receipt_state(connection, &session_log_id, request_id).await?;
    if let CommandEvent::HandedBack {
        queue_order,
        entry_version,
        ..
    } = command
        && (state != Some(CommandReceiptState::Claimed)
            || *entry_version < 2
            || *queue_order == 0
            || queued_order(connection, &session_log_id, request_id).await? != Some(*queue_order)
            || is_waiting(connection, &session_log_id, request_id).await?
            || claim_was_held(connection, &session_log_id, request_id).await?)
    {
        return Ok(Err(SessionLogEventRefusal::NotClaimable));
    }
    // A refusal is recorded at admission (opening the record) or at effect (on a waiting or
    // received request whose sender may no longer drive).
    if matches!(command, CommandEvent::Refused { .. }) {
        return Ok(Ok(()));
    }
    if command.opens_record() {
        if state.is_none()
            && !crate::session_attachments::claim_files(
                connection,
                &session_log_id,
                request_id,
                command,
                now,
            )
            .await?
        {
            return Ok(Err(SessionLogEventRefusal::NotClaimable));
        }
        return Ok(match state {
            None => Ok(()),
            Some(_) => Err(SessionLogEventRefusal::RequestOnRecord),
        });
    }
    let Some(state) = state else {
        return Ok(Err(SessionLogEventRefusal::RequestNotOnRecord));
    };
    if let CommandEvent::Claimed { .. } = command
        && !matches!(
            state,
            CommandReceiptState::Received
                | CommandReceiptState::Queued
                | CommandReceiptState::Paused
                | CommandReceiptState::Resumed
        )
    {
        return Ok(Err(SessionLogEventRefusal::NotClaimable));
    }
    if let CommandEvent::EntryChanged {
        target_request_id,
        change,
    } = command
    {
        let target = target_request_id.as_str();
        let listed = is_waiting(connection, &session_log_id, target).await?;
        if matches!(
            change,
            WaitingEntryChange::Held {
                reason: WaitingReason::MayHaveBeenSent
            }
        ) {
            if listed
                || claim_was_held(connection, &session_log_id, target).await?
                || request_id != target
                || state != CommandReceiptState::Claimed
                || queued_order(connection, &session_log_id, target)
                    .await?
                    .is_none()
            {
                return Ok(Err(SessionLogEventRefusal::NotClaimable));
            }
        } else if !listed {
            return Ok(Err(SessionLogEventRefusal::EntryNotWaiting));
        } else if matches!(
            change,
            WaitingEntryChange::Released | WaitingEntryChange::Held { .. }
        ) && receipt_state(connection, &session_log_id, target).await?
            == Some(CommandReceiptState::Claimed)
        {
            return Ok(Err(SessionLogEventRefusal::NotClaimable));
        }
    }
    Ok(Ok(()))
}

/// Applies a command, title or fork event's indexes inside the open save.
pub(crate) async fn apply_command_indexes(
    connection: &mut SqliteConnection,
    ids: &SessionLogIdMint,
    at_ms: i64,
    history_id: &str,
    event: &NewSessionLogEvent,
    event_number: u64,
) -> Result<(), SessionLogStoreError> {
    let session_log_id = session_of_history(connection, history_id).await?;
    let event_id = event.event_id.as_str();
    let request_id = event.request_id.as_str();
    let number = i64::try_from(event_number)
        .map_err(|_| SessionLogStoreError::InvalidRow("event_number"))?;
    let scope = IndexScope {
        connection,
        ids,
        at_ms,
        session_log_id: &session_log_id,
        event_number,
        history_id,
        event_id,
    };
    match &event.payload {
        SessionLogEventPayload::Command { command } => {
            crate::session_attachments::project_command(
                scope.connection,
                &session_log_id,
                request_id,
                command,
                at_ms,
            )
            .await?;
            apply_command(scope, request_id, command).await
        }
        SessionLogEventPayload::TitleChanged { title } => {
            sqlx::query(
                "INSERT INTO session_titles (title_row_id, session_log_id, title, title_event_id, \
                 title_event_number, central_published_event_number, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, NULL, ?, ?) \
                 ON CONFLICT (session_log_id) DO UPDATE SET title = excluded.title, \
                   title_event_id = excluded.title_event_id, \
                   title_event_number = excluded.title_event_number, updated_at = excluded.updated_at",
            )
            .bind(ids.mint_text(at_ms))
            .bind(&session_log_id)
            .bind(title)
            .bind(event_id)
            .bind(number)
            .bind(at_ms)
            .bind(at_ms)
            .execute(&mut *scope.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
            Ok(())
        }
        SessionLogEventPayload::Forked {
            child_session_key,
            cut_item_id,
            ..
        } => {
            sqlx::query(
                "INSERT INTO session_fork_origins (fork_row_id, child_session_key, parent_session_log_id, \
                 parent_history_id, cut_item_id, fork_request_id, forked_event_id, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(ids.mint_text(at_ms))
            .bind(child_session_key)
            .bind(&session_log_id)
            .bind(history_id)
            .bind(cut_item_id.as_ref().map(|id| id.as_str()))
            .bind(request_id)
            .bind(event_id)
            .bind(at_ms)
            .bind(at_ms)
            .execute(&mut *scope.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

struct IndexScope<'scope> {
    event_number: u64,
    connection: &'scope mut SqliteConnection,
    ids: &'scope SessionLogIdMint,
    at_ms: i64,
    session_log_id: &'scope str,
    history_id: &'scope str,
    event_id: &'scope str,
}

impl IndexScope<'_> {
    async fn open_receipt(
        &mut self,
        request_id: &str,
        sender: &str,
        content_sha256: Option<&str>,
        state: CommandReceiptState,
        refusal: Option<&str>,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "INSERT INTO session_command_receipts (receipt_row_id, session_log_id, history_id, request_id, \
             sender_person_id, content_sha256, receipt_state, receipt_event_id, latest_event_id, turn_id, \
             refusal_code, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
        )
        .bind(self.ids.mint_text(self.at_ms))
        .bind(self.session_log_id)
        .bind(self.history_id)
        .bind(request_id)
        .bind(sender)
        .bind(content_sha256)
        .bind(stored_state(state))
        .bind(self.event_id)
        .bind(self.event_id)
        .bind(refusal)
        .bind(self.at_ms)
        .bind(self.at_ms)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }

    async fn set_state(
        &mut self,
        request_id: &str,
        state: CommandReceiptState,
        turn_id: Option<&str>,
        refusal: Option<&str>,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "UPDATE session_command_receipts SET receipt_state = ?, latest_event_id = ?, \
             turn_id = COALESCE(?, turn_id), refusal_code = COALESCE(?, refusal_code), updated_at = ? \
             WHERE session_log_id = ? AND request_id = ?",
        )
        .bind(stored_state(state))
        .bind(self.event_id)
        .bind(turn_id)
        .bind(refusal)
        .bind(self.at_ms)
        .bind(self.session_log_id)
        .bind(request_id)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }

    async fn insert_waiting(
        &mut self,
        request_id: &str,
        order: u32,
        version: u32,
        state: WaitingState,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "INSERT INTO session_waiting_prompts (waiting_row_id, session_log_id, request_id, queue_order, \
             entry_version, paused, queued_event_id, created_at, updated_at) \
             SELECT ?, session_log_id, request_id, ?, ?, ?, receipt_event_id, ?, ? \
             FROM session_command_receipts WHERE session_log_id = ? AND request_id = ?",
        )
        .bind(self.ids.mint_text(self.at_ms))
        .bind(i64::from(order))
        .bind(i64::from(version))
        .bind(i64::from(state == WaitingState::Paused))
        .bind(self.at_ms)
        .bind(self.at_ms)
        .bind(self.session_log_id)
        .bind(request_id)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }

    async fn mark_held(
        &mut self,
        target: &str,
        reason: WaitingReason,
        bump: bool,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query("UPDATE session_waiting_prompts SET paused = 1, hold_reason = ?, entry_version = entry_version + ?, updated_at = ? WHERE session_log_id = ? AND request_id = ?")
            .bind(hold_text(reason)?).bind(i64::from(bump)).bind(self.at_ms).bind(self.session_log_id).bind(target)
            .execute(&mut *self.connection).await.map_err(SessionLogStoreError::from_sqlx)?;
        Ok(())
    }

    async fn remove_waiting(&mut self, request_id: &str) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "DELETE FROM session_waiting_prompts WHERE session_log_id = ? AND request_id = ?",
        )
        .bind(self.session_log_id)
        .bind(request_id)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }

    /// Moves every entry in `from` to `to`, bumping each version, and its receipt with it.
    async fn move_all(
        &mut self,
        from_paused: bool,
        to: CommandReceiptState,
        reason: Option<WaitingReason>,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "UPDATE session_command_receipts SET receipt_state = ?, latest_event_id = ?, updated_at = ? \
             WHERE session_log_id = ? AND request_id IN (SELECT request_id FROM session_waiting_prompts \
               WHERE session_log_id = ? AND paused = ? AND (hold_reason IS NULL OR hold_reason IN ('stopped','restarted','sessionClosed','agentGone','confirmNeeded','behindHeld')))",
        )
        .bind(stored_state(to))
        .bind(self.event_id)
        .bind(self.at_ms)
        .bind(self.session_log_id)
        .bind(self.session_log_id)
        .bind(i64::from(from_paused))
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        sqlx::query(
            "UPDATE session_waiting_prompts SET paused = ?, hold_reason = ?, entry_version = entry_version + 1, updated_at = ? \
             WHERE session_log_id = ? AND paused = ? AND (hold_reason IS NULL OR hold_reason IN ('stopped','restarted','sessionClosed','agentGone','confirmNeeded','behindHeld'))",
        )
        .bind(i64::from(!from_paused))
        .bind(reason.map(hold_text).transpose()?)
        .bind(self.at_ms)
        .bind(self.session_log_id)
        .bind(i64::from(from_paused))
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }

    async fn advance_sender(
        &mut self,
        receipt: &CommandReceipt,
    ) -> Result<(), SessionLogStoreError> {
        let ReceiptAction::Prompt { prompt } = &receipt.action else {
            return Ok(());
        };
        let Some(sequence) = prompt.sender_sequence else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO session_sender_order (sender_order_row_id, session_log_id, sender_person_id, \
             last_sequence, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (session_log_id, sender_person_id) DO UPDATE SET \
               last_sequence = MAX(session_sender_order.last_sequence, excluded.last_sequence), \
               updated_at = excluded.updated_at",
        )
        .bind(self.ids.mint_text(self.at_ms))
        .bind(self.session_log_id)
        .bind(receipt.sender.as_str())
        .bind(i64::try_from(sequence).map_err(|_| SessionLogStoreError::InvalidRow("sender_sequence"))?)
        .bind(self.at_ms)
        .bind(self.at_ms)
        .execute(&mut *self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
        .map(|_| ())
    }
}

fn hold_text(reason: WaitingReason) -> Result<String, SessionLogStoreError> {
    match serde_json::to_value(reason) {
        Ok(serde_json::Value::String(text)) => Ok(text),
        _ => Err(SessionLogStoreError::InvalidRow("hold_reason")),
    }
}

fn refusal_text(code: switchboard_session_payloads::CommandRefusalCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

async fn apply_command(
    mut scope: IndexScope<'_>,
    request_id: &str,
    command: &CommandEvent,
) -> Result<(), SessionLogStoreError> {
    match command {
        CommandEvent::Received { receipt } => {
            scope
                .open_receipt(
                    request_id,
                    receipt.sender.as_str(),
                    Some(receipt.content_sha256.as_str()),
                    CommandReceiptState::Received,
                    None,
                )
                .await?;
            if matches!(receipt.action, ReceiptAction::Archive) {
                sqlx::query("UPDATE session_command_receipts SET archive_request=1 WHERE session_log_id=? AND request_id=?")
                    .bind(scope.session_log_id).bind(request_id).execute(&mut *scope.connection).await.map_err(SessionLogStoreError::from_sqlx)?;
            }
            scope.advance_sender(receipt).await
        }
        CommandEvent::Queued {
            receipt,
            queue_order,
            state,
            waiting_reason,
            ..
        } => {
            let own = command.own_state().unwrap_or(CommandReceiptState::Queued);
            scope
                .open_receipt(
                    request_id,
                    receipt.sender.as_str(),
                    Some(receipt.content_sha256.as_str()),
                    own,
                    None,
                )
                .await?;
            scope
                .insert_waiting(request_id, *queue_order, 1, *state)
                .await?;
            if let Some(reason) = waiting_reason {
                scope.mark_held(request_id, *reason, false).await?;
            }
            scope.advance_sender(receipt).await
        }
        CommandEvent::HandedBack {
            queue_order,
            entry_version,
            ..
        } => {
            sqlx::query(
                "UPDATE session_command_receipts SET receipt_state = 'queued', turn_id = NULL, \
                 latest_event_id = ?, updated_at = ? WHERE session_log_id = ? AND request_id = ?",
            )
            .bind(scope.event_id)
            .bind(scope.at_ms)
            .bind(scope.session_log_id)
            .bind(request_id)
            .execute(&mut *scope.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
            scope
                .insert_waiting(
                    request_id,
                    *queue_order,
                    *entry_version,
                    WaitingState::Queued,
                )
                .await
        }
        CommandEvent::Refused {
            sender,
            content_sha256,
            reason,
        } => {
            let reason = refusal_text(*reason);
            match receipt_state(scope.connection, scope.session_log_id, request_id).await? {
                None => {
                    scope
                        .open_receipt(
                            request_id,
                            sender.as_str(),
                            Some(content_sha256.as_str()),
                            CommandReceiptState::Refused,
                            Some(&reason),
                        )
                        .await
                }
                Some(_) => {
                    scope.remove_waiting(request_id).await?;
                    scope
                        .set_state(
                            request_id,
                            CommandReceiptState::Refused,
                            None,
                            Some(&reason),
                        )
                        .await
                }
            }
        }
        CommandEvent::Retired { sender, .. } => {
            scope
                .open_receipt(
                    request_id,
                    sender.as_str(),
                    None,
                    CommandReceiptState::Retired,
                    None,
                )
                .await
        }
        CommandEvent::Claimed { turn_id, .. } => {
            scope.remove_waiting(request_id).await?;
            scope
                .set_state(
                    request_id,
                    CommandReceiptState::Claimed,
                    turn_id.as_ref().map(|turn| turn.as_str()),
                    None,
                )
                .await
        }
        CommandEvent::Placed { turn_id, .. } => {
            scope.remove_waiting(request_id).await?;
            scope
                .set_state(
                    request_id,
                    CommandReceiptState::Placed,
                    Some(turn_id.as_str()),
                    None,
                )
                .await
        }
        CommandEvent::SeenAtAgent => {
            scope.remove_waiting(request_id).await?;
            scope
                .set_state(request_id, CommandReceiptState::SeenAtAgent, None, None)
                .await
        }
        CommandEvent::Ended { outcome } => {
            scope.remove_waiting(request_id).await?;
            let (state, refusal) = match outcome {
                CommandEndOutcome::Done => (CommandReceiptState::Ended, None),
                CommandEndOutcome::FailedBeforeEffect { reason } => (
                    CommandReceiptState::FailedBeforeEffect,
                    Some(refusal_text(*reason)),
                ),
            };
            scope
                .set_state(request_id, state, None, refusal.as_deref())
                .await
        }
        CommandEvent::EntryChanged {
            target_request_id,
            change,
        } => {
            let target = target_request_id.as_str();
            match change {
                WaitingEntryChange::Held {
                    reason: WaitingReason::MayHaveBeenSent,
                } => {
                    // The claim removed its row. Its original receipt still owns the place
                    // and prompt. This new list version must reject every pre-claim edit.
                    let order = queued_order(scope.connection, scope.session_log_id, target)
                        .await?
                        .ok_or(SessionLogStoreError::InvalidRow("queued receipt"))?;
                    let version = u32::try_from(scope.event_number)
                        .map_err(|_| SessionLogStoreError::InvalidRow("entry_version"))?;
                    scope
                        .insert_waiting(target, order, version, WaitingState::Paused)
                        .await?;
                    return scope
                        .mark_held(target, WaitingReason::MayHaveBeenSent, false)
                        .await;
                }
                WaitingEntryChange::Held { reason } => {
                    scope.mark_held(target, *reason, true).await?
                }
                WaitingEntryChange::Released => {
                    sqlx::query(
                        "UPDATE session_waiting_prompts SET paused = 0, hold_reason = NULL, entry_version = entry_version + 1, \
                         updated_at = ? WHERE session_log_id = ? AND request_id = ?",
                    )
                    .bind(scope.at_ms)
                    .bind(scope.session_log_id)
                    .bind(target)
                    .execute(&mut *scope.connection)
                    .await
                    .map_err(SessionLogStoreError::from_sqlx)?;
                }
                WaitingEntryChange::Cancelled
                | WaitingEntryChange::PulledBack
                | WaitingEntryChange::Expired => {
                    scope.remove_waiting(target).await?;
                    if receipt_state(scope.connection, scope.session_log_id, target).await?
                        == Some(CommandReceiptState::Claimed)
                    {
                        return Ok(());
                    }
                }
            }
            scope
                .set_state(target, CommandEvent::entry_state(*change), None, None)
                .await
        }
        CommandEvent::QueuePaused { waiting_reason, .. } => {
            scope
                .move_all(false, CommandReceiptState::Paused, *waiting_reason)
                .await
        }
        CommandEvent::QueueResumed => {
            scope
                .move_all(true, CommandReceiptState::Queued, None)
                .await
        }
    }
}

/// The sender's last admitted prompt sequence in a session, 0 before the first (R69). A stored
/// sequence below zero is refused as an invalid row, never read as "no prompt yet".
pub(crate) async fn sender_last_sequence(
    connection: &mut SqliteConnection,
    session_log_id: &str,
    sender: &str,
) -> Result<u64, SessionLogStoreError> {
    let last: Option<i64> = sqlx::query_scalar(
        "SELECT last_sequence FROM session_sender_order WHERE session_log_id = ? AND sender_person_id = ?",
    )
    .bind(session_log_id)
    .bind(sender)
    .fetch_optional(&mut *connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    match last {
        None => Ok(0),
        Some(last) => {
            u64::try_from(last).map_err(|_| SessionLogStoreError::InvalidRow("last_sequence"))
        }
    }
}

#[cfg(test)]
#[path = "command_projection_test.rs"]
mod tests;
