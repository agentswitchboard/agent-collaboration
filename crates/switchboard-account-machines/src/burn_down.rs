use crate::run_rate::{HOUR_MS, QuotaRunRateEstimate};
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    ProfileIneligibilityReason as Reason, ProfileLoadSnapshot, ProfileQuotaHealth, QuotaFreshness,
    QuotaWindow, QuotaWindowKind, RateLimitReachedType, WEEKLY_QUOTA_FLOOR_CUSHION_BPS,
    WeeklyQuotaFloorBps,
};

pub const DRAIN_POOL_RESET_HORIZON_MS: i64 = 172_800_000;
pub const SHORT_SURVIVAL_SAFETY_BUFFER_BPS: u32 = 100;
pub const WEEKLY_SURVIVAL_SAFETY_BUFFER_BPS: u32 = 200;
pub const WEEKLY_FLOOR_CUSHION_BPS: u16 = WEEKLY_QUOTA_FLOOR_CUSHION_BPS;
pub const REACTIVE_RECONNECT_MIN_RUNWAY_MS: i64 = 900_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CapacityTier {
    Drain,
    Normal,
    Conserve,
    CreditReserve,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurnDown {
    pub tier: CapacityTier,
    pub weight: u32,
}

/// A block that came only from timed windows ends once every window has reset:
/// either the provider named a window limit, or no limit was named, ordinary
/// usage was never refused on its own and a window ran out. An independent
/// ordinary-usage refusal, an account-wide limit, spend control and any window
/// without a reset time stay blocked until the provider reports otherwise.
fn window_block_has_elapsed(quota: &ProfileQuotaHealth, now_ms: i64) -> bool {
    let window_limit = match quota.rate_limit_reached_type {
        Some(
            RateLimitReachedType::ShortWindow
            | RateLimitReachedType::WeeklyWindow
            | RateLimitReachedType::RollingWindow,
        ) => true,
        None => {
            quota.ordinary_usage_allowed != Some(false)
                && quota.windows.iter().any(QuotaWindow::exhausted)
        }
        Some(
            RateLimitReachedType::SpendLimit
            | RateLimitReachedType::ModelBucket
            | RateLimitReachedType::AccountQuota,
        ) => false,
    };
    window_limit
        && quota.spend_control_reached != Some(true)
        && !quota.windows.is_empty()
        && quota
            .windows
            .iter()
            .all(|w| w.resets_at_ms.is_some_and(|at| now_ms >= at))
}

/// Window exhaustion can switch the source of capacity. Account-wide limits cannot.
pub(crate) fn uses_credit_reserve(
    quota: &ProfileQuotaHealth,
    floor: Option<WeeklyQuotaFloorBps>,
    now_ms: i64,
) -> Result<bool, Reason> {
    // A windowless provider supplies its own retry deadline. A windowed block that
    // came only from timed windows ends once every window has reset.
    if (quota.windows.is_empty() && quota.reset_at_ms.is_some_and(|at| now_ms >= at))
        || window_block_has_elapsed(quota, now_ms)
    {
        return Ok(false);
    }
    if quota.ordinary_usage_allowed == Some(false) {
        return Err(Reason::OrdinaryUsageDisallowed);
    }
    if quota.spend_control_reached == Some(true) {
        return Err(Reason::SpendControlReached);
    }
    if matches!(
        quota.rate_limit_reached_type,
        Some(
            RateLimitReachedType::SpendLimit
                | RateLimitReachedType::ModelBucket
                | RateLimitReachedType::AccountQuota
        )
    ) {
        return Err(Reason::RateLimitReached);
    }
    let exhausted = quota.windows.iter().any(QuotaWindow::exhausted);
    if quota.credits_unlimited == Some(true) && (quota.windows.is_empty() || exhausted) {
        return floor
            .is_none()
            .then_some(true)
            .ok_or(Reason::RateLimitReached);
    }
    if exhausted || quota.rate_limit_reached_type.is_some() {
        return Err(Reason::RateLimitReached);
    }
    Ok(false)
}

pub fn assess_burn_down(
    quota: Option<&ProfileQuotaHealth>,
    floor: Option<WeeklyQuotaFloorBps>,
    load: ProfileLoadSnapshot,
    rates: &BTreeMap<u32, QuotaRunRateEstimate>,
    limit_id: Option<&str>,
    now_ms: i64,
) -> Result<BurnDown, Reason> {
    let reserve = quota.map_or(Ok(false), |q| uses_credit_reserve(q, floor, now_ms))?;
    let mut headroom = 10_000_u32;
    let mut drain = false;
    let mut conserve = false;
    if let Some(q) = quota {
        // A bucket past its reset has started over, like a window.
        if let Some(bucket) = limit_id
            .and_then(|id| q.buckets.get(id))
            .filter(|bucket| !bucket.resets_at_ms.is_some_and(|reset| now_ms >= reset))
        {
            if bucket.exhausted() {
                return Err(Reason::BucketExhausted);
            }
            if let Some(percent) = bucket
                .remaining_percent()
                .or_else(|| bucket.used_percent().map(|used| 100 - used))
            {
                headroom = u32::from(percent) * 100;
            }
        }
        for window in &q.windows {
            // A window past its reset has started over: its recorded usage, and the
            // weekly floor measured against it, no longer apply.
            if window.resets_at_ms.is_some_and(|reset| now_ms >= reset) {
                conserve = true;
                continue;
            }
            let weekly = window.kind == QuotaWindowKind::Weekly;
            let remaining = window.remaining_basis_points();
            let minimum = if weekly {
                floor.map_or(0, |f| u32::from(f.as_bps()))
            } else {
                0
            };
            if weekly && remaining <= minimum && minimum > 0 {
                return Err(Reason::BelowWeeklyQuotaFloor);
            }
            let available = remaining.saturating_sub(minimum);
            if weekly && floor.is_some() && available <= u32::from(WEEKLY_FLOOR_CUSHION_BPS) {
                conserve = true;
            }
            headroom = headroom.min(available);
            let buffer = if weekly {
                WEEKLY_SURVIVAL_SAFETY_BUFFER_BPS
            } else {
                SHORT_SURVIVAL_SAFETY_BUFFER_BPS
            };
            let rate = rates.get(&window.window_minutes);
            if rate.is_some_and(|r| r.freshness == QuotaFreshness::Stale) {
                conserve = true;
            }
            let Some(reset) = window.resets_at_ms else {
                continue;
            };
            let left = reset.saturating_sub(now_ms);
            if left <= 0 {
                conserve = true;
                continue;
            }
            let burn = rate.and_then(|r| r.bps_per_hour).unwrap_or_default();
            let projected =
                (u128::from(burn) * u128::from(left.unsigned_abs())).div_ceil(u128::from(HOUR_MS));
            if u128::from(available) < projected + u128::from(buffer)
                || rate
                    .and_then(|r| r.projected_exhaustion_ms)
                    .is_some_and(|at| {
                        at.saturating_sub(now_ms) < REACTIVE_RECONNECT_MIN_RUNWAY_MS && at < reset
                    })
            {
                conserve = true;
            }
            if weekly && left <= DRAIN_POOL_RESET_HORIZON_MS {
                drain = true;
            }
        }
    }
    let tier = if reserve {
        CapacityTier::CreditReserve
    } else if conserve {
        CapacityTier::Conserve
    } else if drain {
        CapacityTier::Drain
    } else {
        CapacityTier::Normal
    };
    if quota.is_none_or(|q| {
        q.windows.is_empty() && limit_id.is_none_or(|id| !q.buckets.contains_key(id))
    }) {
        headroom = 1;
    }
    let pressure = 1_u64
        + u64::from(load.active_sessions)
        + u64::from(load.in_flight_reservations)
        + u64::from(load.five_min_load_units);
    let weight = (u64::from(headroom) * 10_000
        / (10_000 + u64::from(load.run_rate_bps_per_hour.unwrap_or(0)))
        / pressure)
        .max(1);
    Ok(BurnDown {
        tier,
        weight: u32::try_from(weight).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
#[path = "burn_down_test.rs"]
mod tests;
