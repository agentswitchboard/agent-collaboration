//! AGY 1.5.29 commits a protobuf step even when ACP reports end_turn for a refusal.
//! Only the error field is decoded. Planner output never supplies quota evidence.
use chrono::{DateTime, TimeDelta, Utc};
use prost::Message;
use serde::Deserialize;
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaRefusal {
    pub model: Option<String>,
    pub reset_at: Option<DateTime<Utc>>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("native turn quota inspection unavailable")]
pub struct InspectionUnavailable;

#[derive(Message, Clone, PartialEq)]
struct TrajectoryStep {
    #[prost(int32, tag = "1")]
    kind: i32,
    #[prost(message, optional, tag = "24")]
    error: Option<ErrorMessage>,
}
#[derive(Message, Clone, PartialEq)]
struct ErrorMessage {
    #[prost(bytes = "vec", tag = "3")]
    description: Vec<u8>,
}

#[derive(Deserialize)]
struct Envelope {
    error: GoogleError,
}
#[derive(Deserialize)]
struct GoogleError {
    code: i64,
    status: Option<String>,
    #[serde(default)]
    details: Vec<ErrorDetail>,
}
#[derive(Deserialize)]
struct ErrorDetail {
    reason: Option<String>,
    metadata: Option<QuotaMetadata>,
}
#[derive(Deserialize)]
struct QuotaMetadata {
    model: Option<String>,
    #[serde(rename = "quotaResetTimeStamp")]
    timestamp: Option<String>,
    #[serde(rename = "quotaResetDelay")]
    delay: Option<String>,
}

fn reset_delay(value: &str) -> Option<TimeDelta> {
    let mut remaining = value;
    let mut seconds = 0_i64;
    for (unit, factor) in [('h', 3600), ('m', 60)] {
        if let Some((number, rest)) = remaining.split_once(unit) {
            let value = number.parse::<u32>().ok()?;
            seconds = seconds.checked_add(i64::from(value) * factor)?;
            remaining = rest;
        }
    }
    if remaining.is_empty() {
        return (!value.is_empty())
            .then(|| TimeDelta::try_seconds(seconds))
            .flatten();
    }
    let tail = remaining.strip_suffix('s')?;
    let (whole, fraction) = tail.split_once('.').unwrap_or((tail, ""));
    if fraction.len() > 9 || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let nanos = format!("{fraction:0<9}").parse::<u32>().ok()?;
    TimeDelta::new(
        seconds.checked_add(i64::from(whole.parse::<u32>().ok()?))?,
        nanos,
    )
}

fn decode_error(
    payload: &[u8],
    now: DateTime<Utc>,
) -> Result<Option<QuotaRefusal>, InspectionUnavailable> {
    let step = TrajectoryStep::decode(payload).map_err(|_| InspectionUnavailable)?;
    if step.kind != 17 {
        return Ok(None);
    }
    let error = step.error.ok_or(InspectionUnavailable)?;
    let bytes = &error.description;
    for (index, _) in bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'{')
        .take(64)
    {
        let Some(fragment) = bytes.get(index..) else {
            continue;
        };
        let Ok(envelope) =
            Envelope::deserialize(&mut serde_json::Deserializer::from_slice(fragment))
        else {
            continue;
        };
        let rpc = envelope.error;
        if rpc.code != 429
            || !(rpc.status.as_deref() == Some("RESOURCE_EXHAUSTED")
                || rpc
                    .details
                    .iter()
                    .any(|d| d.reason.as_deref() == Some("QUOTA_EXHAUSTED")))
        {
            continue;
        }
        let metadata = rpc.details.iter().filter_map(|d| d.metadata.as_ref());
        let model = metadata.clone().find_map(|m| m.model.clone());
        let reset_at = metadata
            .clone()
            .find_map(|m| m.timestamp.as_ref()?.parse::<DateTime<Utc>>().ok())
            .or_else(|| {
                metadata
                    .into_iter()
                    .find_map(|m| now.checked_add_signed(reset_delay(m.delay.as_deref()?)?))
            });
        return Ok(Some(QuotaRefusal { model, reset_at }));
    }
    Ok(None)
}
fn conversation_database(home: &Path, session: &str) -> Result<PathBuf, InspectionUnavailable> {
    if uuid::Uuid::parse_str(session).is_err() || !home.is_absolute() {
        return Err(InspectionUnavailable);
    }
    Ok(home
        .join(".gemini/antigravity-cli/conversations")
        .join(format!("{session}.db")))
}

async fn open_steps(path: &Path) -> Result<SqliteConnection, InspectionUnavailable> {
    // SQLite may need to recreate WAL shared memory. query_only prevents table writes.
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .pragma("query_only", "ON"),
    )
    .await
    .map_err(|_| InspectionUnavailable)
}
pub async fn turn_cursor(home: &Path, session: &str) -> Result<i64, InspectionUnavailable> {
    let db = conversation_database(home, session)?;
    if !tokio::fs::try_exists(&db)
        .await
        .map_err(|_| InspectionUnavailable)?
    {
        return Ok(-1);
    }
    let mut connection = open_steps(&db).await?;
    sqlx::query_scalar("SELECT COALESCE(MAX(idx),-1) FROM steps")
        .fetch_one(&mut connection)
        .await
        .map_err(|_| InspectionUnavailable)
}

pub fn quota_banner(text: &str) -> bool {
    let Some(interval)=text.trim().strip_prefix("⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in ").and_then(|s|s.strip_suffix('.')) else{return false;};
    reset_delay(interval).is_some()
}

pub async fn inspect_turn(
    home: &Path,
    session: &str,
    cursor: Option<i64>,
    now: DateTime<Utc>,
) -> Result<Option<QuotaRefusal>, InspectionUnavailable> {
    let start = cursor.ok_or(InspectionUnavailable)?;
    let mut connection = open_steps(&conversation_database(home, session)?).await?;
    let rows = sqlx::query(
        "SELECT idx,step_type,status,CASE WHEN step_type=17 THEN step_payload END AS error_payload
        FROM steps WHERE idx>? ORDER BY idx",
    )
    .bind(start)
    .fetch_all(&mut connection)
    .await
    .map_err(|_| InspectionUnavailable)?;
    let mut planner = false;
    for row in rows {
        let kind: i64 = row
            .try_get("step_type")
            .map_err(|_| InspectionUnavailable)?;
        match kind {
            15 => planner = true,
            17 => {
                let bytes: Vec<u8> = row
                    .try_get("error_payload")
                    .map_err(|_| InspectionUnavailable)?;
                if let Some(quota) = decode_error(&bytes, now)? {
                    return Ok(Some(quota));
                }
            }
            _ => {}
        }
    }
    if planner {
        Ok(None)
    } else {
        Err(InspectionUnavailable)
    }
}

#[cfg(test)]
#[path = "antigravity_steps_test.rs"]
mod tests;
