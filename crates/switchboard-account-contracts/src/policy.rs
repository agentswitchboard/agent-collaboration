#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPolicyDescriptor {
    pub supports_quota_telemetry: bool,
    pub supports_device_code_onboarding: bool,
    pub supports_extension_projection: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProfileIneligibilityReason {
    Disabled,
    Draining,
    Retired,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    AuthUnavailable,
    QuotaUnavailable,
    OrdinaryUsageDisallowed,
    SpendControlReached,
    RateLimitReached,
    BucketExhausted,
    CooldownActive,
    PersonalCrossPersonForbidden,
    BelowWeeklyQuotaFloor,
    HarnessMismatch,
    RuntimeUnhealthy,
}

pub const MAX_WEEKLY_QUOTA_FLOOR_BPS: u16 = 1_500;
pub const WEEKLY_QUOTA_FLOOR_CUSHION_BPS: u16 = 300;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u16")]
pub struct WeeklyQuotaFloorBps(u16);
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("weekly quota floor exceeds 1500 basis points")]
pub struct InvalidWeeklyQuotaFloor;
impl TryFrom<u16> for WeeklyQuotaFloorBps {
    type Error = InvalidWeeklyQuotaFloor;
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        (value <= MAX_WEEKLY_QUOTA_FLOOR_BPS)
            .then_some(Self(value))
            .ok_or(InvalidWeeklyQuotaFloor)
    }
}
impl WeeklyQuotaFloorBps {
    pub const fn as_bps(self) -> u16 {
        self.0
    }
}

/// A pool contains exactly one credential ownership class.
pub type EligibilityScope = crate::CredentialClass;
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ExhaustionScope {
    pub machine_id: workspace_ids::MachineId,
    pub harness: crate::AccountHarnessKind,
    pub eligibility: EligibilityScope,
}
