#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPolicyDescriptor {
    pub supports_quota_telemetry: bool,
    pub supports_device_code_onboarding: bool,
    pub supports_extension_projection: bool,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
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
    CreditsBlockedByPolicy,
    HarnessMismatch,
    RuntimeUnhealthy,
}

pub const WEEKLY_QUOTA_FLOOR_CUSHION_BPS: u16 = 300;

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
