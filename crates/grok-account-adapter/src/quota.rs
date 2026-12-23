use crate::GrokAdapterError as Error;
use serde::Deserialize;
use switchboard_account_contracts::{ProfileQuotaHealth, QuotaWindow, RateLimitReachedType};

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

pub fn parse_grok_rate_limit_error(bytes: &[u8], now_ms: i64) -> Result<ProfileQuotaHealth, Error> {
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

#[derive(Deserialize)]
struct Window {
    #[serde(alias = "windowMinutes", alias = "duration_minutes")]
    window_minutes: Option<u32>,
    #[serde(alias = "usedPercent", alias = "utilization")]
    used_percent: Option<u8>,
    used: Option<u64>,
    remaining: Option<u64>,
    limit: Option<u64>,
    #[serde(
        alias = "reset",
        alias = "reset_at",
        alias = "resets_at",
        alias = "resetAt",
        alias = "reset_at_ms"
    )]
    resets_at_ms: Option<Reset>,
}
impl Window {
    fn parse(self, default_minutes: Option<u32>) -> Result<QuotaWindow, Error> {
        let minutes = self
            .window_minutes
            .or(default_minutes)
            .ok_or(Error::InvalidQuota)?;
        let percent = match (self.used_percent, self.limit, self.used, self.remaining) {
            (Some(percent), None, None, None) => percent,
            (None, Some(limit), used, remaining) if limit > 0 => {
                let consumed = used
                    .or_else(|| remaining.and_then(|r| limit.checked_sub(r)))
                    .ok_or(Error::InvalidQuota)?;
                if consumed > limit || remaining.is_some_and(|r| r != limit - consumed) {
                    return Err(Error::InvalidQuota);
                }
                u8::try_from(u128::from(consumed) * 100 / u128::from(limit))
                    .map_err(|_| Error::InvalidQuota)?
            }
            _ => return Err(Error::InvalidQuota),
        };
        QuotaWindow::from_minutes(
            minutes,
            percent,
            self.resets_at_ms.map(Reset::millis).transpose()?,
        )
        .map_err(|_| Error::InvalidQuota)
    }
}

#[derive(Deserialize)]
struct Usage {
    weekly: Option<Window>,
    rolling: Option<Window>,
    #[serde(default)]
    windows: Vec<Window>,
    #[serde(default, alias = "rateLimited")]
    rate_limited: bool,
    #[serde(default, alias = "spendControlReached")]
    spend_control_reached: bool,
    error: Option<serde_json::Value>,
    status: Option<String>,
    #[serde(rename = "isAuthenticated")]
    is_authenticated: Option<bool>,
    #[serde(flatten)]
    single: Window,
}

pub fn parse_grok_usage_json(bytes: &[u8], now_ms: i64) -> Result<ProfileQuotaHealth, Error> {
    let data: Usage = serde_json::from_slice(bytes).map_err(|_| Error::InvalidQuota)?;
    if data.error.is_some()
        || data.is_authenticated == Some(false)
        || !matches!(
            data.status.as_deref(),
            None | Some("ok" | "authenticated" | "success")
        )
    {
        return Err(Error::InvalidQuota);
    }
    let mut windows = data
        .windows
        .into_iter()
        .map(|w| w.parse(None))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(w) = data.weekly {
        windows.push(w.parse(Some(10080))?);
    }
    if let Some(w) = data.rolling {
        windows.push(w.parse(None)?);
    }
    if windows.is_empty() {
        windows.push(data.single.parse(Some(10080))?);
    }
    windows.sort_by_key(|w| w.window_minutes);
    if windows
        .windows(2)
        .any(|pair| matches!(pair,[a,b] if a.window_minutes==b.window_minutes))
    {
        return Err(Error::InvalidQuota);
    }
    Ok(ProfileQuotaHealth {
        observed_at_ms: now_ms,
        ordinary_usage_allowed: Some(!data.rate_limited && !data.spend_control_reached),
        spend_control_reached: Some(data.spend_control_reached),
        rate_limit_reached_type: data
            .rate_limited
            .then_some(RateLimitReachedType::AccountQuota),
        windows,
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod tests;
