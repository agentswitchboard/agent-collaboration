use crate::account_block::{AccountBlock, account_block};
use crate::run_rate::{HOUR_MS, QuotaRunRateEstimate};
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    CreditUsagePolicy, ProfileIneligibilityReason as Reason, ProfileLoadSnapshot,
    ProfileQuotaHealth, QuotaFreshness, QuotaWindowKind, RateLimitReachedType,
    WEEKLY_QUOTA_FLOOR_CUSHION_BPS, WeeklyQuotaFloorBps,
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
    /// Nothing says how much is left. It serves before an account that needs credits.
    Unknown,
    CreditReserve,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BurnDown {
    pub tier: CapacityTier,
    pub weight: u32,
}

/// Window exhaustion can switch the source of capacity. Account-wide limits cannot.
pub(crate) fn uses_credit_reserve(
    quota: &ProfileQuotaHealth,
    floor: Option<WeeklyQuotaFloorBps>,
    credit_policy: CreditUsagePolicy,
    now_ms: i64,
) -> Result<bool, Reason> {
    let released = matches!(account_block(quota), AccountBlock::Until(at) if at <= now_ms);
    if !released && quota.spend_control_reached == Some(true) {
        return Err(Reason::SpendControlReached);
    }
    if !released
        && matches!(
            quota.rate_limit_reached_type,
            Some(
                RateLimitReachedType::SpendLimit
                    | RateLimitReachedType::ModelBucket
                    | RateLimitReachedType::AccountQuota
            )
        )
    {
        return Err(Reason::RateLimitReached);
    }
    let floor = floor.filter(|f| f.as_bps() > 0);
    let mut weekly = false;
    let mut exhausted = !released
        && (quota.ordinary_usage_allowed == Some(false) || quota.rate_limit_reached_type.is_some());
    for window in &quota.windows {
        if window.resets_at_ms.is_some_and(|at| at <= now_ms) {
            continue;
        }
        if window.kind == QuotaWindowKind::Weekly {
            weekly = true;
            if floor.is_some_and(|f| window.remaining_basis_points() <= u32::from(f.as_bps())) {
                return Err(Reason::BelowWeeklyQuotaFloor);
            }
        }
        exhausted |= window.exhausted();
    }
    if !exhausted {
        return Ok(false);
    }
    if !quota.credits_summary().has_available_credits() {
        return Err(if quota.ordinary_usage_allowed == Some(false) {
            Reason::OrdinaryUsageDisallowed
        } else {
            Reason::RateLimitReached
        });
    }
    if floor.is_some() && !weekly {
        return Err(Reason::BelowWeeklyQuotaFloor);
    }
    match credit_policy {
        CreditUsagePolicy::Allow => Ok(true),
        CreditUsagePolicy::Disallow => Err(Reason::CreditsBlockedByPolicy),
    }
}

pub fn assess_burn_down(
    quota: Option<&ProfileQuotaHealth>,
    floor: Option<WeeklyQuotaFloorBps>,
    credit_policy: CreditUsagePolicy,
    load: ProfileLoadSnapshot,
    rates: &BTreeMap<u32, QuotaRunRateEstimate>,
    limit_id: Option<&str>,
    now_ms: i64,
) -> Result<BurnDown, Reason> {
    let floor = floor.filter(|f| f.as_bps() > 0);
    let reserve = quota.map_or(Ok(false), |q| {
        uses_credit_reserve(q, floor, credit_policy, now_ms)
    })?;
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
    let unknown = quota.is_none_or(|q| {
        q.windows.is_empty() && limit_id.is_none_or(|id| !q.buckets.contains_key(id))
    });
    let tier = if reserve {
        CapacityTier::CreditReserve
    } else if unknown {
        CapacityTier::Unknown
    } else if conserve {
        CapacityTier::Conserve
    } else if drain {
        CapacityTier::Drain
    } else {
        CapacityTier::Normal
    };
    if unknown {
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
