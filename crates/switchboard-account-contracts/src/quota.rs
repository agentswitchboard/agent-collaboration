use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("usage must be a percentage from 0 through 100")]
pub struct InvalidPercentage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaWindowKind {
    Short,
    Weekly,
    Rolling,
}
impl QuotaWindowKind {
    pub const fn from_minutes(minutes: u32) -> Self {
        match minutes {
            0..=1440 => Self::Short,
            10080.. => Self::Weekly,
            _ => Self::Rolling,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid quota window duration or capacity")]
pub struct InvalidQuotaWindow;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaWindow {
    pub window_minutes: u32,
    pub kind: QuotaWindowKind,
    used_percent: u8,
    remaining_basis_points: u32,
    pub resets_at_ms: Option<i64>,
}
impl QuotaWindow {
    pub fn new(
        window_minutes: u32,
        kind: QuotaWindowKind,
        used_percent: u8,
        remaining_basis_points: u32,
        resets_at_ms: Option<i64>,
    ) -> Result<Self, InvalidQuotaWindow> {
        if window_minutes == 0 || used_percent > 100 || remaining_basis_points > 10_000 {
            return Err(InvalidQuotaWindow);
        }
        Ok(Self {
            window_minutes,
            kind,
            used_percent,
            remaining_basis_points,
            resets_at_ms,
        })
    }
    pub fn from_minutes(
        window_minutes: u32,
        used_percent: u8,
        resets_at_ms: Option<i64>,
    ) -> Result<Self, InvalidQuotaWindow> {
        Self::new(
            window_minutes,
            QuotaWindowKind::from_minutes(window_minutes),
            used_percent,
            100u32.saturating_sub(u32::from(used_percent)) * 100,
            resets_at_ms,
        )
    }
    pub const fn used_percent(self) -> u8 {
        self.used_percent
    }
    pub const fn remaining_basis_points(self) -> u32 {
        self.remaining_basis_points
    }
    pub const fn exhausted(&self) -> bool {
        self.used_percent == 100 || self.remaining_basis_points == 0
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
    ShortWindow,
    WeeklyWindow,
    RollingWindow,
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
    /// Account-wide retry deadline when the provider supplies no window utilization.
    pub reset_at_ms: Option<i64>,
    pub windows: Vec<QuotaWindow>,
    pub credits_unlimited: Option<bool>,
    pub buckets: BTreeMap<String, BucketQuotaHealth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaUpdateKind {
    AuthoritativeFull,
    SparseIncremental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuotaFreshness {
    Fresh,
    Stale,
    #[default]
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuotaRunRateConfidence {
    #[default]
    Unknown,
    Insufficient,
    Low,
    Normal,
    Stale,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaRunRateObservation {
    pub observed_at_ms: i64,
    pub window_minutes: u32,
    pub reset_at_ms: i64,
    pub remaining_bps: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProfileLoadSnapshot {
    pub active_sessions: u32,
    pub in_flight_reservations: u32,
    pub five_min_load_units: u32,
    pub run_rate_bps_per_hour: Option<u32>,
    pub confidence: QuotaRunRateConfidence,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowExhaustionSummary {
    pub kind: QuotaWindowKind,
    pub window_minutes: u32,
    pub remaining_percent: u8,
    pub remaining_bps: u32,
    pub resets_at_ms: Option<i64>,
    pub time_until_reset_ms: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileExhaustionBreakdown {
    pub profile_id: crate::AccountProfileId,
    pub label: crate::ProfileLabel,
    pub credential: crate::CredentialClass,
    pub reason: crate::ProfileIneligibilityReason,
    pub windows: Vec<WindowExhaustionSummary>,
    pub load: ProfileLoadSnapshot,
}
