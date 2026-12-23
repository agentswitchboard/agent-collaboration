use crate::CursorAdapterError as Error;
use serde::Deserialize;
use switchboard_account_contracts::{ProfileQuotaHealth, RateLimitReachedType};

#[derive(Deserialize)]
#[serde(untagged)]
enum Reset {
    Millis(i64),
    Timestamp(String),
}
impl Reset {
    fn millis(self) -> Result<i64, Error> {
        let reset = match self {
            Self::Millis(ms) => ms,
            Self::Timestamp(s) => chrono::DateTime::parse_from_rfc3339(&s)
                .map_err(|_| Error::InvalidQuota)?
                .timestamp_millis(),
        };
        if reset < 0 {
            return Err(Error::InvalidQuota);
        }
        Ok(reset)
    }
}
#[derive(Default, Deserialize)]
struct Limit {
    #[serde(alias = "status_code", alias = "statusCode")]
    status: Option<u16>,
    #[serde(alias = "type")]
    code: Option<String>,
    #[serde(alias = "retryAfterSecs", alias = "retry_after")]
    retry_after_secs: Option<u64>,
    #[serde(
        alias = "reset_at",
        alias = "resets_at_ms",
        alias = "resetAt",
        alias = "reset"
    )]
    reset_at_ms: Option<Reset>,
    error: Option<serde_json::Value>,
    spend_control_reached: Option<bool>,
}

pub fn parse_cursor_rate_limit_error(
    bytes: &[u8],
    now_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let mut outer: Limit = serde_json::from_slice(bytes).map_err(|_| Error::InvalidQuota)?;
    let detail = match outer.error.take() {
        Some(serde_json::Value::Object(fields)) => {
            Some(serde_json::from_value::<Limit>(fields.into()).map_err(|_| Error::InvalidQuota)?)
        }
        Some(serde_json::Value::String(code)) => {
            outer.code = Some(code);
            None
        }
        None => None,
        _ => return Err(Error::InvalidQuota),
    };
    let mut limit = detail.unwrap_or_default();
    let code = limit
        .code
        .as_deref()
        .or(outer.code.as_deref())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let spend = matches!(
        code.as_str(),
        "spend_limit" | "spend_limit_reached" | "spend_limit_exceeded" | "spend_control_reached"
    ) || limit.spend_control_reached.or(outer.spend_control_reached) == Some(true);
    if !spend
        && limit.status.or(outer.status) != Some(429)
        && !matches!(
            code.as_str(),
            "429"
                | "rate_limited"
                | "rate_limit"
                | "rate_limit_error"
                | "rate_limit_exceeded"
                | "quota_exhausted"
                | "usage_limit"
                | "usage_limit_reached"
                | "usage_limit_exceeded"
                | "insufficient_quota"
        )
    {
        return Err(Error::InvalidQuota);
    }
    let reset = match limit.reset_at_ms.take().or(outer.reset_at_ms) {
        Some(reset) => Some(reset.millis()?),
        None => limit
            .retry_after_secs
            .or(outer.retry_after_secs)
            .map(|secs| {
                i64::try_from(secs)
                    .ok()
                    .and_then(|s| s.checked_mul(1000))
                    .and_then(|ms| now_ms.checked_add(ms))
                    .ok_or(Error::InvalidQuota)
            })
            .transpose()?,
    };
    let health = ProfileQuotaHealth {
        reset_at_ms: reset,
        observed_at_ms: now_ms,
        ordinary_usage_allowed: Some(false),
        spend_control_reached: Some(spend),
        rate_limit_reached_type: Some(if spend {
            RateLimitReachedType::SpendLimit
        } else {
            RateLimitReachedType::AccountQuota
        }),
        ..Default::default()
    };
    Ok(health)
}

pub fn observe_runtime_turn_ok(now_ms: i64) -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        observed_at_ms: now_ms,
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        rate_limit_reached_type: None,
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod tests;
