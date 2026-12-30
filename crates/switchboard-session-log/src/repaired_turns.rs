//! The turns a start closed, for the Lead who waits for a helper's turn to end (T-0286).

use sqlx::{Row, sqlite::SqliteRow};
use switchboard_session_payloads::TurnId;

use crate::SessionLogKey;

/// One open turn closed by startup repair (R40, T-0286).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairedTurn {
    pub session: SessionLogKey,
    pub turn_id: TurnId,
    /// The input correlated with TurnStarted, when the publisher supplied one.
    pub agent_turn_id: Option<String>,
    /// Millisecond timestamp from the turn's `TurnStarted` event so a clean stop, crash
    /// repair, and normal turn end derive the same deterministic notice request id.
    pub started_at_ms: i64,
}

/// The notice of a turn that was just closed. Its other columns serve only that notice: when one
/// cannot be read the turn is closed all the same, and the log says why nobody hears of it.
pub(super) fn repaired_turn(
    session: Option<&SessionLogKey>,
    history_id: &str,
    row: &SqliteRow,
) -> Option<RepairedTurn> {
    let turn_id: TurnId = row.try_get::<&str, _>("turn_id").ok()?.parse().ok()?;
    let started = row
        .try_get::<&str, _>("started_event_id")
        .and_then(|event| Ok((event, row.try_get::<i64, _>("created_at")?)));
    match (session, started) {
        (Some(session), Ok((event, created_at))) => Some(RepairedTurn {
            session: session.clone(),
            turn_id,
            agent_turn_id: row
                .try_get::<Option<String>, _>("agent_turn_id")
                .ok()
                .flatten(),
            started_at_ms: uuid_v7_timestamp_ms(event).unwrap_or(created_at),
        }),
        (None, _) => {
            tracing::warn!(
                %history_id,
                turn_id = %turn_id.as_str(),
                "skipping repaired turn notice: its session could not be read"
            );
            None
        }
        (Some(_), Err(error)) => {
            tracing::warn!(
                %history_id,
                turn_id = %turn_id.as_str(),
                %error,
                "skipping repaired turn notice: when it started could not be read"
            );
            None
        }
    }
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
