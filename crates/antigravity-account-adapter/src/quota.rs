//! Pure parsing of `agy usage --json` in all three upstream shapes.
use crate::{AntigravityAdapterError as Error, parse_rfc3339_unix_ms};
use serde::Deserialize;
use switchboard_account_contracts::{
    BucketQuotaHealth, ProfileQuotaHealth, QuotaWindow, QuotaWindowKind, RateLimitReachedType,
};

const GEMINI_PREFIX: &str = "gemini-";
const THIRD_PARTY_PREFIX: &str = "3p-";

#[derive(Deserialize)]
struct RawBucket {
    id: String,
    window: String,
    remaining_fraction: f64,
    #[serde(default)]
    reset_time: Option<String>,
    #[serde(default)]
    disabled: bool,
}

#[derive(Deserialize)]
struct Group {
    buckets: Vec<RawBucket>,
}

#[derive(Deserialize)]
struct UsageData {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct UsageCommand {
    name: String,
    data: UsageData,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Report {
    Envelope {
        status: String,
        command: UsageCommand,
    },
    Named {
        groups: Vec<Group>,
    },
    Groups(Vec<Group>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Gemini,
    ThirdParty,
}

fn malformed(reason: &'static str) -> Error {
    Error::MalformedUsage { reason }
}

fn text_field(value: &str, reason: &'static str) -> Result<(), Error> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(malformed(reason));
    }
    Ok(())
}

/// `5h`, `30m`, `1d`, `1w`, `daily` and `weekly`. Other spellings stay model buckets.
fn window_minutes(window: &str) -> Option<u32> {
    match window {
        "daily" => return Some(1_440),
        "weekly" => return Some(10_080),
        _ => {}
    }
    let unit = window.chars().next_back()?;
    let count: u32 = window.strip_suffix(unit)?.parse().ok()?;
    let per_unit = match unit {
        'm' => 1,
        'h' => 60,
        'd' => 1_440,
        'w' => 10_080,
        _ => return None,
    };
    count.checked_mul(per_unit).filter(|minutes| *minutes > 0)
}

/// Remaining capacity as (used percent, remaining basis points). Only a truly empty or
/// disabled bucket is exhausted: a sliver of headroom never rounds up to 100 % used.
fn capacity(fraction: f64, disabled: bool) -> Result<(u8, u32), Error> {
    if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
        return Err(malformed("remaining_fraction outside 0..=1"));
    }
    if disabled || fraction == 0.0 {
        return Ok((100, 0));
    }
    let used = ((1.0 - fraction) * 100.0).round();
    let used = (0u8..=99)
        .find(|candidate| f64::from(*candidate) >= used)
        .unwrap_or(99);
    let remaining = (fraction * 10_000.0).ceil();
    let remaining_bps = (1u32..=10_000)
        .find(|candidate| f64::from(*candidate) >= remaining)
        .unwrap_or(10_000);
    Ok((used, remaining_bps))
}

fn reset(raw: Option<String>) -> Result<Option<i64>, Error> {
    raw.map(|text| {
        parse_rfc3339_unix_ms(&text).map_err(|_| malformed("reset_time is not RFC 3339"))
    })
    .transpose()
}

fn groups(bytes: &[u8]) -> Result<Vec<Group>, Error> {
    match serde_json::from_slice(bytes).map_err(|_| malformed("not a usage report"))? {
        Report::Envelope { status, command } => {
            if status != "SUCCESS" || command.name != "usage" {
                return Err(malformed("usage command did not succeed"));
            }
            Ok(command.data.groups)
        }
        Report::Named { groups } | Report::Groups(groups) => Ok(groups),
    }
}

fn reached_type(window: &QuotaWindow) -> RateLimitReachedType {
    match window.kind {
        QuotaWindowKind::Short => RateLimitReachedType::ShortWindow,
        QuotaWindowKind::Weekly => RateLimitReachedType::WeeklyWindow,
        QuotaWindowKind::Rolling => RateLimitReachedType::RollingWindow,
    }
}

/// Parse an authoritative usage report. Every bucket is validated, `gemini-*` buckets
/// with a known window govern ordinary usage, and every `gemini-*` and `3p-*` bucket
/// is kept by id. Other families are validated and then ignored.
pub fn parse_agy_usage_json(
    bytes: &[u8],
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let mut health = ProfileQuotaHealth {
        observed_at_ms,
        ..ProfileQuotaHealth::default()
    };
    let mut gemini_bucket_exhausted = false;
    for bucket in groups(bytes)?.into_iter().flat_map(|group| group.buckets) {
        text_field(&bucket.id, "invalid bucket id")?;
        text_field(&bucket.window, "invalid bucket window")?;
        let (used, remaining_bps) = capacity(bucket.remaining_fraction, bucket.disabled)?;
        let resets_at_ms = reset(bucket.reset_time)?;
        let family = if bucket.id.starts_with(GEMINI_PREFIX) {
            Family::Gemini
        } else if bucket.id.starts_with(THIRD_PARTY_PREFIX) {
            Family::ThirdParty
        } else {
            continue;
        };
        let mut entry = BucketQuotaHealth::new(
            bucket.id.clone(),
            Some(used),
            Some(100 - used),
            resets_at_ms,
        )
        .map_err(|_| malformed("invalid bucket"))?;
        if family == Family::Gemini {
            gemini_bucket_exhausted |= entry.exhausted();
        }
        if let Some(minutes) = window_minutes(&bucket.window) {
            let window = QuotaWindow::new(
                minutes,
                QuotaWindowKind::from_minutes(minutes),
                used,
                remaining_bps,
                resets_at_ms,
            )
            .map_err(|_| malformed("invalid window"))?;
            entry = BucketQuotaHealth::from_window(bucket.id.clone(), window);
            if family == Family::Gemini {
                health.windows.push(window);
            }
        }
        if health.buckets.insert(bucket.id, entry).is_some() {
            return Err(malformed("duplicate bucket id"));
        }
    }
    if health.buckets.is_empty() {
        return Err(malformed("no Gemini or third-party usage buckets"));
    }
    let exhausted_window = health.windows.iter().find(|window| window.exhausted());
    let blocked = exhausted_window.is_some() || gemini_bucket_exhausted;
    health.rate_limit_reached_type = match exhausted_window {
        Some(window) => Some(reached_type(window)),
        None if blocked => Some(RateLimitReachedType::ModelBucket),
        None => None,
    };
    health.ordinary_usage_allowed = Some(!blocked);
    // Authoritative reports always state both flags, so a recovered profile reads healthy.
    health.spend_control_reached = Some(false);
    Ok(health)
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod tests;
