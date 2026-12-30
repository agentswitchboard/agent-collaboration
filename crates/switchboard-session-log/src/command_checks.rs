//! Whether a command event may be saved now, from the request's stored standing.
use sqlx::{Row, SqliteConnection};
use switchboard_session_payloads::{CommandReceiptState, WaitingReason, WaitingReasonKind};

use super::{decode_state, session_of_history};
use crate::{
    SessionLogCodec, SessionLogEventPayload, SessionLogStoreError,
    command_events::{
        CommandEvent, CommandReceipt, ReceiptAction, WaitingEntryChange, WaitingState,
    },
    session_log_commit::{NewSessionLogEvent, SessionLogEventRefusal},
    session_rows::stored_event,
};

pub(super) async fn receipt_state(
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
    let original = stored_event(&SessionLogCodec::production(), &row, 0)?;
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
    let codec = SessionLogCodec::production();
    for row in events {
        let record = codec
            .decode(
                row.try_get(0)?,
                row.try_get(1)?,
                row.try_get(2)?,
                request.to_owned(),
                row.try_get(3)?,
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
