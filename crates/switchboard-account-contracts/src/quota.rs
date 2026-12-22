use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("usage must be a percentage from 0 through 100")]
pub struct InvalidPercentage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaWindow {
    used_percent: u8,
    pub window_minutes: Option<u32>,
    pub resets_at_ms: Option<i64>,
}

impl QuotaWindow {
    pub fn new(
        used_percent: u8,
        window_minutes: Option<u32>,
        resets_at_ms: Option<i64>,
    ) -> Result<Self, InvalidPercentage> {
        if used_percent > 100 {
            return Err(InvalidPercentage);
        }
        Ok(Self {
            used_percent,
            window_minutes,
            resets_at_ms,
        })
    }

    pub fn used_percent(self) -> u8 {
        self.used_percent
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketQuotaHealth {
    pub limit_id: String,
    used_percent: Option<u8>,
    remaining_percent: Option<u8>,
    pub resets_at_ms: Option<i64>,
}

impl BucketQuotaHealth {
    pub fn new(
        limit_id: String,
        used_percent: Option<u8>,
        remaining_percent: Option<u8>,
        resets_at_ms: Option<i64>,
    ) -> Result<Self, InvalidPercentage> {
        if used_percent.is_some_and(|p| p > 100) || remaining_percent.is_some_and(|p| p > 100) {
            return Err(InvalidPercentage);
        }
        Ok(Self {
            limit_id,
            used_percent,
            remaining_percent,
            resets_at_ms,
        })
    }
    pub fn used_percent(&self) -> Option<u8> {
        self.used_percent
    }
    pub fn remaining_percent(&self) -> Option<u8> {
        self.remaining_percent
    }
    pub fn exhausted(&self) -> bool {
        self.used_percent == Some(100) || self.remaining_percent == Some(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitReachedType {
    PrimaryWindow,
    SecondaryWindow,
    SpendLimit,
    ModelBucket,
    AccountQuota,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileQuotaHealth {
    pub observed_at_ms: i64,
    pub ordinary_usage_allowed: Option<bool>,
    pub spend_control_reached: Option<bool>,
    pub rate_limit_reached_type: Option<RateLimitReachedType>,
    pub primary: Option<QuotaWindow>,
    pub secondary: Option<QuotaWindow>,
    pub credits_unlimited: Option<bool>,
    pub buckets: BTreeMap<String, BucketQuotaHealth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaUpdateKind {
    AuthoritativeFull,
    SparseIncremental,
}
