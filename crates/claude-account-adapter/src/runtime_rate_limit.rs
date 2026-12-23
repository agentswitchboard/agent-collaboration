//! The rate-limit status Claude reports while a turn runs: the SDK's
//! `rate_limit_event.rate_limit_info`, which the Claude ACP adapter forwards on a
//! `usage_update` under `_meta["_claude/rateLimit"]`.
use crate::{ClaudeAdapterError as Error, ClaudeRateLimitRejection, rate_limit_health};
use serde::Deserialize;
use std::collections::BTreeMap;
use switchboard_account_contracts::{BucketQuotaHealth, ProfileQuotaHealth, RateLimitReachedType};

/// The weekly model limits Claude reports by name, and the model family each covers.
const MODEL_LIMITS: [(&str, &str); 2] =
    [("seven_day_opus", "opus"), ("seven_day_sonnet", "sonnet")];

/// The model limit a Claude model draws on: the bucket a model-scoped rejection
/// names, which selection checks for that model. A model outside every named
/// family draws only on the profile-wide limits.
#[must_use]
pub fn claude_model_limit_id(model: &str) -> Option<&'static str> {
    let model = model.to_ascii_lowercase();
    MODEL_LIMITS
        .iter()
        .find(|(_, family)| model.contains(family))
        .map(|(limit, _)| *limit)
}

/// The model limit a bucket of this name records, when it is one Claude names.
pub(crate) fn claude_model_limit_named(name: &str) -> Option<&'static str> {
    MODEL_LIMITS
        .iter()
        .find(|(limit, _)| *limit == name)
        .map(|(limit, _)| *limit)
}

/// Where the Claude ACP adapter puts the SDK's rate-limit status on a usage update.
pub const CLAUDE_RATE_LIMIT_META_KEY: &str = "_claude/rateLimit";

const FIVE_HOUR_MINUTES: u32 = 300;
const SEVEN_DAY_MINUTES: u32 = 10_080;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RawStatus {
    Allowed,
    AllowedWarning,
    Rejected,
}

/// Only the fields the account controller acts on. The SDK adds utilization and
/// overage detail that selection does not need.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRateLimitInfo {
    status: RawStatus,
    /// Unix seconds.
    #[serde(default)]
    resets_at: Option<i64>,
    #[serde(default)]
    rate_limit_type: Option<String>,
}

fn malformed(reason: &'static str) -> Error {
    Error::MalformedUsage { reason }
}

fn reset_ms(seconds: Option<i64>) -> Result<Option<i64>, Error> {
    seconds
        .map(|at| {
            if at < 0 {
                return Err(malformed("resetsAt is negative"));
            }
            at.checked_mul(1000)
                .ok_or_else(|| malformed("resetsAt out of range"))
        })
        .transpose()
}

/// A rejection of one model's weekly limit exhausts that bucket alone: the profile
/// stays usable for every other model, and the bucket recovers at its reset.
fn model_bucket(
    name: &str,
    resets_at_ms: Option<i64>,
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let bucket = BucketQuotaHealth::new(name.to_owned(), Some(100), Some(0), resets_at_ms)
        .map_err(|_| malformed("invalid model bucket"))?;
    Ok(ProfileQuotaHealth {
        observed_at_ms,
        buckets: BTreeMap::from([(name.to_owned(), bucket)]),
        ..ProfileQuotaHealth::default()
    })
}

/// A rejection of one model's weekly limit exhausts that bucket alone: the profile
/// stays usable for every other model, and the bucket recovers at its reset.
/// Parse one runtime rate-limit status into the health it implies for this profile.
/// A rejection blocks the profile (or one model bucket) until its reset. An allowed
/// status is only a hint: sent as a sparse update it never clears an earlier block.
pub fn parse_claude_rate_limit_info(
    bytes: &[u8],
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let raw: RawRateLimitInfo =
        serde_json::from_slice(bytes).map_err(|_| malformed("not a rate-limit status"))?;
    let resets_at_ms = reset_ms(raw.resets_at)?;
    match raw.status {
        RawStatus::Allowed | RawStatus::AllowedWarning => Ok(ProfileQuotaHealth {
            observed_at_ms,
            ordinary_usage_allowed: Some(true),
            ..ProfileQuotaHealth::default()
        }),
        RawStatus::Rejected => {
            let rejection = |kind, window_minutes| ClaudeRateLimitRejection {
                kind,
                window_minutes,
                resets_at_ms,
            };
            let rejection = match raw.rate_limit_type.as_deref() {
                None => rejection(RateLimitReachedType::AccountQuota, None),
                Some("five_hour") => {
                    rejection(RateLimitReachedType::ShortWindow, Some(FIVE_HOUR_MINUTES))
                }
                Some("seven_day") => {
                    rejection(RateLimitReachedType::WeeklyWindow, Some(SEVEN_DAY_MINUTES))
                }
                Some("overage") => rejection(RateLimitReachedType::SpendLimit, None),
                Some(name) if MODEL_LIMITS.iter().any(|(limit, _)| *limit == name) => {
                    return model_bucket(name, resets_at_ms, observed_at_ms);
                }
                Some(_) => return Err(malformed("unknown rate-limit type")),
            };
            rate_limit_health(rejection, observed_at_ms)
        }
    }
}

/// Read the rate-limit status, if any, out of one serialized ACP `UsageUpdate`. A
/// usage report without `_meta["_claude/rateLimit"]` says nothing about limits.
pub fn parse_claude_usage_update_rate_limit(
    usage_json: &str,
    observed_at_ms: i64,
) -> Result<Option<ProfileQuotaHealth>, Error> {
    let usage: serde_json::Value =
        serde_json::from_str(usage_json).map_err(|_| malformed("not a usage update"))?;
    let Some(status) = usage
        .get("_meta")
        .and_then(|meta| meta.get(CLAUDE_RATE_LIMIT_META_KEY))
    else {
        return Ok(None);
    };
    let bytes = serde_json::to_vec(status).map_err(|_| malformed("not a rate-limit status"))?;
    parse_claude_rate_limit_info(&bytes, observed_at_ms).map(Some)
}

#[cfg(test)]
#[path = "runtime_rate_limit_test.rs"]
mod tests;
