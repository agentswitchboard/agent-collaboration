use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("usage must be a percentage from 0 through 100")]
pub struct InvalidPercentage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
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
    window: Option<QuotaWindow>,
    pub limit_id: String,
    used_percent: Option<u8>,
    remaining_percent: Option<u8>,
    pub resets_at_ms: Option<i64>,
}

impl BucketQuotaHealth {
    /// Keep the original basis points when the provider reports a window per model family.
    #[must_use]
    pub fn from_window(limit_id: String, window: QuotaWindow) -> Self {
        Self {
            limit_id,
            used_percent: Some(window.used_percent()),
            remaining_percent: Some(100 - window.used_percent()),
            resets_at_ms: window.resets_at_ms,
            window: Some(window),
        }
    }
    pub fn window(&self) -> Option<QuotaWindow> {
        self.window
    }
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
            window: None,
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
    OrdinaryQuotaReached,
    /// Ordinary quota may use credits, but only a healthy full read ends this refusal.
    UntimedOrdinaryQuota,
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
    /// Omitted on sparse updates. An explicit None summary clears prior credits.
    pub credits_availability: Option<CreditsSummary>,
    pub credits_unlimited: Option<bool>,
    pub credits_in_use: Option<bool>,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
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
/// Endpoints for one profile, window and reset, ordered by time then observation ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunRateSpan {
    pub first: QuotaRunRateObservation,
    pub last: QuotaRunRateObservation,
    /// At least one observation strictly between the endpoint times.
    pub has_middle: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct ProfileLoadSnapshot {
    pub active_sessions: u32,
    pub in_flight_reservations: u32,
    pub five_min_load_units: u32,
    pub run_rate_bps_per_hour: Option<u32>,
    pub confidence: QuotaRunRateConfidence,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    pub owner_person_id: crate::PersonId,
    pub auth_method: crate::HarnessAuthMethod,
    pub credit_policy: crate::CreditUsagePolicy,
    pub credits_summary: CreditsSummary,
    pub credits_blocked_by_policy: bool,
    pub weekly_quota_floor_bps: Option<crate::WeeklyQuotaFloorBps>,
    pub reason: crate::ProfileIneligibilityReason,
    pub windows: Vec<WindowExhaustionSummary>,
    pub load: ProfileLoadSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CreditBalance(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CreditBalanceError {
    #[error("Switchboard requires a nonnegative decimal credit balance")]
    InvalidDecimal,
}

impl CreditBalance {
    pub fn new(value: impl Into<String>) -> Result<Self, CreditBalanceError> {
        let value = value.into();
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let valid = match value.split_once('.') {
            Some((whole, fraction)) => digits(whole) && digits(fraction),
            None => digits(&value),
        };
        valid
            .then_some(Self(value))
            .ok_or(CreditBalanceError::InvalidDecimal)
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_positive(&self) -> bool {
        self.0.bytes().any(|b| matches!(b, b'1'..=b'9'))
    }
}

impl TryFrom<String> for CreditBalance {
    type Error = CreditBalanceError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}
impl From<CreditBalance> for String {
    fn from(value: CreditBalance) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CreditsSummary {
    #[default]
    None,
    AvailableUnknownBalance,
    Limited {
        balance: CreditBalance,
    },
    Unlimited,
}

impl CreditsSummary {
    pub fn has_available_credits(&self) -> bool {
        match self {
            Self::None => false,
            Self::Limited { balance } => balance.is_positive(),
            Self::AvailableUnknownBalance | Self::Unlimited => true,
        }
    }
}

impl ProfileQuotaHealth {
    pub fn credits_summary(&self) -> CreditsSummary {
        match &self.credits_availability {
            Some(summary) => summary.clone(),
            None if self.credits_unlimited == Some(true) => CreditsSummary::Unlimited,
            None => CreditsSummary::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinnedModelLimit<'a> {
    WindowsOnly,
    AnyBucket,
    Bucket(&'a str),
}

#[cfg(test)]
#[path = "quota_test.rs"]
mod tests;
