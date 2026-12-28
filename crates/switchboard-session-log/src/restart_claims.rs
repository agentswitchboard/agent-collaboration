//! A prompt the stopped Router had claimed may have been sent. A start puts it back in the list,
//! held for a person, because nothing else tells anyone about it.

use sqlx::{Row, sqlite::SqliteRow};
use switchboard_session_payloads::WaitingReason;

use super::{SessionLogRepairReport, restart_pause::save_queue_repair, session_of};
use crate::{
    SessionLogStoreError, WaitingEntryChange,
    command_events::CommandEvent,
    command_projection::{claim_was_held, queued_order},
    session_log_commit::SaveScope,
    session_rows::reported_row_id,
};

pub(crate) const RECOVER_CLAIMS_SQL: &str =
    "SELECT r.session_log_id, r.request_id, r.receipt_row_id, h.session_key
        FROM session_command_receipts r
        JOIN session_headers h ON h.session_log_id=r.session_log_id AND h.current_history_id=r.history_id
        WHERE r.receipt_state='claimed' AND NOT EXISTS
        (SELECT 1 FROM session_waiting_prompts w WHERE w.session_log_id=r.session_log_id AND w.request_id=r.request_id)";

/// A claim whose own rows cannot be read stays as it is stored and is named in the report, so
/// the other claims are still put back and a Router that can read it does so on its next start.
pub(super) async fn recover_uncertain_prompts(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
    report: &mut SessionLogRepairReport,
) -> Result<(), SessionLogStoreError> {
    let claims = sqlx::query(RECOVER_CLAIMS_SQL)
        .fetch_all(&mut *scope.connection)
        .await?;
    for claim in &claims {
        if let Err(error) = recover_claim(scope, claim, at_ms).await {
            report.leave(
                session_of(claim).as_ref(),
                "session_command_receipts",
                reported_row_id(claim, "receipt_row_id"),
                error,
            )?;
            report.unreadable_claims = report.unreadable_claims.saturating_add(1);
        }
    }
    Ok(())
}

/// A claimed immediate command has no queue position. Only a claim whose opening receipt queued
/// a prompt, and that has no recovery event yet, is held.
async fn recover_claim(
    scope: &mut SaveScope<'_>,
    claim: &SqliteRow,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    let session: &str = claim.try_get("session_log_id")?;
    let request_id: &str = claim.try_get("request_id")?;
    if queued_order(scope.connection, session, request_id)
        .await?
        .is_none()
    {
        // No original queue receipt and no waiting entry. No caller
        // can retry or take back these bytes after an uncertain send.
        return crate::session_attachments::release_claim(scope.connection, session, request_id)
            .await;
    }
    if claim_was_held(scope.connection, session, request_id).await? {
        return Ok(());
    }
    let held = CommandEvent::EntryChanged {
        target_request_id: request_id
            .parse()
            .map_err(|_| SessionLogStoreError::InvalidRow("request_id"))?,
        change: WaitingEntryChange::Held {
            reason: WaitingReason::MayHaveBeenSent,
        },
    };
    save_queue_repair(scope, session, request_id.to_owned(), held, at_ms).await
}
