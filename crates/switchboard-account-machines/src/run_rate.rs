use switchboard_account_contracts::{
    QuotaFreshness, QuotaRunRateConfidence as Confidence, RunRateSpan,
};

pub const NORMAL_CONFIDENCE_MIN_SPAN_MS: i64 = 900_000;
pub(crate) const HOUR_MS: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuotaRunRateEstimate {
    pub freshness: QuotaFreshness,
    pub confidence: Confidence,
    pub bps_per_hour: Option<u32>,
    pub projected_exhaustion_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
pub struct QuotaRunRateEstimator {
    freshness_window_ms: i64,
}

impl QuotaRunRateEstimator {
    pub fn new(freshness_window_ms: i64) -> Self {
        Self {
            freshness_window_ms,
        }
    }
    /// Whether something observed then still counts now.
    pub fn is_fresh(self, now_ms: i64, observed_at_ms: i64) -> bool {
        now_ms.saturating_sub(observed_at_ms) <= self.freshness_window_ms
    }
    pub fn estimate(self, now_ms: i64, observations: Option<RunRateSpan>) -> QuotaRunRateEstimate {
        let Some(RunRateSpan {
            first,
            last,
            has_middle,
        }) = observations
        else {
            return QuotaRunRateEstimate::default();
        };
        if now_ms >= last.reset_at_ms || !self.is_fresh(now_ms, last.observed_at_ms) {
            return QuotaRunRateEstimate {
                freshness: QuotaFreshness::Stale,
                confidence: Confidence::Stale,
                ..Default::default()
            };
        }
        let span = last.observed_at_ms.abs_diff(first.observed_at_ms);
        if span == 0 {
            return QuotaRunRateEstimate {
                freshness: QuotaFreshness::Fresh,
                confidence: Confidence::Insufficient,
                ..Default::default()
            };
        }
        let burned = first.remaining_bps.saturating_sub(last.remaining_bps);
        let rate = u32::try_from(u64::from(burned) * HOUR_MS / span).unwrap_or(u32::MAX);
        let runway = (u64::from(last.remaining_bps) * HOUR_MS).checked_div(u64::from(rate));
        let normal = last.observed_at_ms.saturating_sub(first.observed_at_ms)
            >= NORMAL_CONFIDENCE_MIN_SPAN_MS
            && has_middle;
        QuotaRunRateEstimate {
            freshness: QuotaFreshness::Fresh,
            confidence: if normal {
                Confidence::Normal
            } else {
                Confidence::Low
            },
            bps_per_hour: Some(rate),
            projected_exhaustion_ms: runway
                .map(|ms| last.observed_at_ms.saturating_add_unsigned(ms)),
        }
    }
}

#[cfg(test)]
#[path = "run_rate_test.rs"]
mod tests;
