//! Whether a command event may be saved now, from the request's stored standing.
use sqlx::SqliteConnection;
use switchboard_session_payloads::CommandReceiptState;

use super::{receipt_state, session_of_history};
use crate::{
    SessionLogCodec, SessionLogEventPayload, SessionLogStoreError,
    command_events::{CommandEvent, CommandReceipt, ReceiptAction},
    session_log_commit::{NewSessionLogEvent, SessionLogEventRefusal},
    session_rows::stored_event,
};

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

/// A claim can also belong to an immediate command. Only an original queued
/// receipt supplies the prompt and authority needed to put it back.
async fn was_queued(
    connection: &mut SqliteConnection,
    session_log_id: &str,
    request_id: &str,
    order: u32,
) -> Result<bool, SessionLogStoreError> {
    let row = sqlx::query(
        "SELECT e.format_version, e.encoding, e.event_kind, e.request_id, e.body \
         FROM session_command_receipts r JOIN session_events e ON e.event_id = r.receipt_event_id \
         WHERE r.session_log_id = ? AND r.request_id = ? AND e.request_id = r.request_id",
    )
    .bind(session_log_id)
    .bind(request_id)
    .fetch_one(connection)
    .await
    .map_err(SessionLogStoreError::from_sqlx)?;
    let original = stored_event(&SessionLogCodec::production(), &row, 0)?;
    Ok(matches!(original.payload, SessionLogEventPayload::Command {
        command: CommandEvent::Queued {
            queue_order,
            receipt: CommandReceipt { action: ReceiptAction::Prompt { .. }, .. },
            ..
        }
    } if queue_order == order))
}

/// Only a saved hand-back allows another claim after a claim (R61).
pub(crate) async fn check_command(
    connection: &mut SqliteConnection,
    history_id: &str,
    event: &NewSessionLogEvent,
    command: &CommandEvent,
) -> Result<Result<(), SessionLogEventRefusal>, SessionLogStoreError> {
    let session_log_id = session_of_history(connection, history_id).await?;
    let request_id = event.request_id.as_str();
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
            || !was_queued(connection, &session_log_id, request_id, *queue_order).await?)
    {
        return Ok(Err(SessionLogEventRefusal::NotClaimable));
    }
    // A refusal is recorded at admission (opening the record) or at effect (on a waiting or
    // received request whose sender may no longer drive).
    if matches!(command, CommandEvent::Refused { .. }) {
        return Ok(Ok(()));
    }
    if command.opens_record() {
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
        target_request_id, ..
    } = command
        && !is_waiting(connection, &session_log_id, target_request_id.as_str()).await?
    {
        return Ok(Err(SessionLogEventRefusal::EntryNotWaiting));
    }
    Ok(Ok(()))
}
