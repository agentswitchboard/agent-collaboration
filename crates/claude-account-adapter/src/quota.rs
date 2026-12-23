//! Pure quota mapping: a structured usage report, or a rate-limit refusal seen at runtime.
use crate::ClaudeAdapterError as Error;
use serde::Deserialize;
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    BucketQuotaHealth, ProfileQuotaHealth, QuotaWindow, RateLimitReachedType,
};

const FIVE_HOUR_MINUTES: u32 = 300;
const SEVEN_DAY_MINUTES: u32 = 10_080;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    utilization: f64,
    #[serde(default)]
    resets_at: Option<String>,
}

fn malformed(reason: &'static str) -> Error {
    Error::MalformedUsage { reason }
}

fn used_percent(utilization: f64) -> Result<u8, Error> {
    if !utilization.is_finite() || !(0.0..=100.0).contains(&utilization) {
        return Err(malformed("utilization outside 0..=100"));
    }
    // Round up so a nearly spent window is never reported as having room.
    let rounded = utilization.ceil();
    (0u8..=100)
        .find(|candidate| f64::from(*candidate) >= rounded)
        .ok_or_else(|| malformed("utilization outside 0..=100"))
}

fn reset(raw: Option<String>) -> Result<Option<i64>, Error> {
    raw.map(|text| {
        chrono::DateTime::parse_from_rfc3339(&text)
            .map(|at| at.timestamp_millis())
            .map_err(|_| malformed("resets_at is not RFC 3339"))
    })
    .transpose()
}

fn window(minutes: u32, raw: RawWindow) -> Result<QuotaWindow, Error> {
    QuotaWindow::from_minutes(
        minutes,
        used_percent(raw.utilization)?,
        reset(raw.resets_at)?,
    )
    .map_err(|_| malformed("invalid window"))
}

/// Parse a usage report shaped `{"five_hour": {...}, "seven_day": {...}, "<bucket>": {...}}`.
/// Each window carries `utilization` (percent used) and an optional RFC 3339 `resets_at`.
/// `null` means the window does not apply. Other named windows become model buckets.
pub fn parse_claude_usage_json(
    bytes: &[u8],
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let raw: BTreeMap<String, Option<RawWindow>> =
        serde_json::from_slice(bytes).map_err(|_| malformed("not a usage report"))?;
    let mut health = ProfileQuotaHealth {
        observed_at_ms,
        ..ProfileQuotaHealth::default()
    };
    for (name, value) in raw {
        let Some(value) = value else { continue };
        match name.as_str() {
            "five_hour" => health.windows.push(window(FIVE_HOUR_MINUTES, value)?),
            "seven_day" => health.windows.push(window(SEVEN_DAY_MINUTES, value)?),
            _ => {
                if name.trim().is_empty() || name.chars().any(char::is_control) {
                    return Err(malformed("invalid bucket name"));
                }
                let used = used_percent(value.utilization)?;
                let bucket = BucketQuotaHealth::new(
                    name.clone(),
                    Some(used),
                    Some(100 - used),
                    reset(value.resets_at)?,
                )
                .map_err(|_| malformed("invalid bucket"))?;
                health.buckets.insert(name, bucket);
            }
        }
    }
    if health.windows.is_empty() && health.buckets.is_empty() {
        return Err(malformed("no usage windows"));
    }
    let exhausted = health.windows.iter().any(QuotaWindow::exhausted);
    health.ordinary_usage_allowed = Some(!exhausted);
    if exhausted {
        health.rate_limit_reached_type = health.windows.iter().find(|w| w.exhausted()).map(|w| {
            if w.window_minutes >= SEVEN_DAY_MINUTES {
                RateLimitReachedType::WeeklyWindow
            } else {
                RateLimitReachedType::ShortWindow
            }
        });
    }
    Ok(health)
}

/// An authoritative refusal (HTTP 429 or the CLI's limit message) for one profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeRateLimitRejection {
    pub kind: RateLimitReachedType,
    pub window_minutes: Option<u32>,
    pub resets_at_ms: Option<i64>,
}

/// The health a refusal implies: no ordinary usage until the reset, on this profile only.
pub fn rate_limit_health(
    rejection: ClaudeRateLimitRejection,
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let windows = rejection
        .window_minutes
        .map(|minutes| QuotaWindow::from_minutes(minutes, 100, rejection.resets_at_ms))
        .transpose()
        .map_err(|_| malformed("invalid rate-limit window"))?
        .into_iter()
        .collect();
    // Without a window, the refusal's own deadline is the only thing that can end it.
    let reset_at_ms = rejection
        .window_minutes
        .is_none()
        .then_some(rejection.resets_at_ms)
        .flatten();
    Ok(ProfileQuotaHealth {
        observed_at_ms,
        ordinary_usage_allowed: Some(false),
        spend_control_reached: Some(rejection.kind == RateLimitReachedType::SpendLimit),
        rate_limit_reached_type: Some(rejection.kind),
        reset_at_ms,
        windows,
        ..ProfileQuotaHealth::default()
    })
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod tests;
