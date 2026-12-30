//! D35: a restart pauses every prompt still waiting to run until someone acts. It pauses what
//! may still run by itself; a prompt already held for a person keeps its reason.

use sqlx::{Connection, Row};

use super::{
    SessionLogRepairReport, append_repair_event, move_newest_event_number, next_event_number,
    session_of,
};
#[cfg(feature = "test-support")]
use crate::session_log_probe::SessionLogFaultPoint;
use crate::{
    SessionLogEventPayload, SessionLogStoreError,
    command_events::{CommandEvent, QueuePauseReason},
    session_log_commit::{MemberWriter, SaveScope},
    session_rows::reported_row_id,
    waiting_rows::damaged_waiting_rows,
};

/// Pauses by one "paused" event per session, each in its own forced save, before anything is
/// served. A claimed entry is not waiting, so it never comes back. A session already wholly
/// paused gets no event, so a second repair after a kill writes nothing more.
///
/// The pause does not read the prompts, so one that cannot be read is paused with the others and
/// then named in the report. Only a session whose pause cannot be saved is left unpaused.
pub(super) async fn pause_waiting_prompts(
    scope: &mut SaveScope<'_>,
    at_ms: i64,
    report: &mut SessionLogRepairReport,
) -> Result<(), SessionLogStoreError> {
    let sessions = sqlx::query(
        "SELECT DISTINCT waiting.session_log_id, headers.session_key \
         FROM session_waiting_prompts AS waiting \
         LEFT JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id \
         WHERE waiting.paused = 0 ORDER BY 1",
    )
    .fetch_all(&mut *scope.connection)
    .await?;
    for row in &sessions {
        let session = session_of(row);
        let paused = match row.try_get::<&str, _>("session_log_id") {
            Ok(session_log_id) => {
                let paused = CommandEvent::QueuePaused {
                    reason: QueuePauseReason::Restart,
                    waiting_reason: QueuePauseReason::Restart.waiting_reason(),
                };
                save_queue_repair(scope, session_log_id, String::new(), paused, at_ms).await
            }
            Err(error) => Err(error.into()),
        };
        match paused {
            Ok(()) => report.paused_sessions = report.paused_sessions.saturating_add(1),
            Err(error) => {
                report.leave(
                    session.as_ref(),
                    "session_headers",
                    reported_row_id(row, "session_log_id"),
                    error,
                )?;
                report.unpaused_sessions.extend(session);
            }
        }
    }
    for damaged in damaged_waiting_rows(scope.connection, scope.codec).await? {
        report.leave(
            damaged.session.as_ref(),
            "session_waiting_prompts",
            damaged.row_id,
            SessionLogStoreError::InvalidRow("waiting prompt"),
        )?;
    }
    Ok(())
}

/// Saves one event about a session's queue in its own forced save.
pub(super) async fn save_queue_repair(
    scope: &mut SaveScope<'_>,
    session_log_id: &str,
    request_id: String,
    command: CommandEvent,
    at_ms: i64,
) -> Result<(), SessionLogStoreError> {
    let mut transaction = scope.connection.begin_with("BEGIN IMMEDIATE").await?;
    let history_id: String = sqlx::query_scalar(
        "SELECT histories.history_id FROM session_headers AS headers \
         JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
           AND histories.session_log_id = headers.session_log_id \
         WHERE headers.session_log_id = ?",
    )
    .bind(session_log_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(SessionLogStoreError::InvalidRow("current_history_id"))?;
    let number = next_event_number(&mut transaction, &history_id).await?;
    let mut writer = MemberWriter {
        codec: scope.codec,
        connection: &mut transaction,
        ids: scope.ids,
        at_ms,
        #[cfg(feature = "test-support")]
        probe: scope.probe,
    };
    append_repair_event(
        &mut writer,
        &history_id,
        number,
        request_id,
        SessionLogEventPayload::Command { command },
    )
    .await?;
    move_newest_event_number(&mut transaction, &history_id, number, at_ms).await?;
    #[cfg(feature = "test-support")]
    crate::session_log_probe::hit(scope.probe, SessionLogFaultPoint::RestartPauseBeforeCommit);
    transaction.commit().await?;
    Ok(())
}
