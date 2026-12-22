#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverPolicyMode {
    SingleAccountOnly,
    MultiAccountFailover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPolicyDescriptor {
    pub failover_mode: FailoverPolicyMode,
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
    OrdinaryUsageDisallowed,
    SpendControlReached,
    RateLimitReached,
    BucketExhausted,
    CooldownActive,
    PersonalCrossPersonForbidden,
    SingleAccountRotationForbidden,
    RuntimeUnhealthy,
}
