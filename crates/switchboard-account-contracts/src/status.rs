use crate::{
    AccountHarnessKind, AccountProfileId, CreditUsagePolicy, CreditsSummary, ExhaustionScope,
    HarnessAuthMethod, PersonId, ProfileAdminStatus, ProfileIneligibilityReason, ProfileLabel,
    ProfileLoadSnapshot, WeeklyQuotaFloorBps, WindowExhaustionSummary,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountHealthStateTag {
    Unknown,
    Healthy,
    Degraded,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileRuntimeStateTag {
    Stopped,
    Starting,
    Ready,
    Unhealthy,
    Stopping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExhaustionEpisodeStateTag {
    Available,
    Opening,
    RetryOpening,
    Exhausted,
    Closing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStatusReason {
    pub profile_id: AccountProfileId,
    pub reason: ProfileIneligibilityReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfilePrincipalStateTag {
    Authenticated,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilePoolStatusEntry {
    pub principal_slot_id: Option<crate::PrincipalSlotId>,
    pub principal_state_tag: ProfilePrincipalStateTag,
    pub profile_id: AccountProfileId,
    pub label: ProfileLabel,
    pub harness: AccountHarnessKind,
    pub owner_person_id: PersonId,
    pub auth_method: HarnessAuthMethod,
    pub admin_status: ProfileAdminStatus,
    /// Provider telemetry at observation time. The selection verdict is ineligibility_reason.
    pub health_state_tag: AccountHealthStateTag,
    pub runtime_state_tag: ProfileRuntimeStateTag,
    pub credit_policy: CreditUsagePolicy,
    pub credits_summary: CreditsSummary,
    pub credits_blocked_by_policy: bool,
    pub weekly_quota_floor_bps: Option<WeeklyQuotaFloorBps>,
    pub windows: Vec<WindowExhaustionSummary>,
    pub ineligibility_reason: Option<ProfileIneligibilityReason>,
    pub load: ProfileLoadSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolExhaustionSummary {
    /// Selection and observation hooks advance this state. Passive reads leave it alone.
    pub exhaustion_episode_state_tag: ExhaustionEpisodeStateTag,
    pub earliest_reset_at_ms: Option<i64>,
    pub time_until_earliest_reset_ms: Option<i64>,
    pub usable_count: u32,
    /// Counts every other profile, including disabled, draining and retired profiles.
    pub blocked_count: u32,
    /// Only profiles refused specifically by CreditsBlockedByPolicy.
    pub blocked_with_credits_count: u32,
    pub reasons: Vec<ProfileStatusReason>,
}

/// Switchboard keeps full-width integers here. The Specta boundary must encode
/// revisions and timestamps beyond JavaScript's Number.MAX_SAFE_INTEGER as strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPoolStatusSnapshot {
    /// Assigned under the snapshot lock. Strictly increasing until Host restart resets it to zero.
    pub snapshot_revision: u64,
    pub observed_at_ms: i64,
    pub scope: ExhaustionScope,
    pub profiles: Vec<ProfilePoolStatusEntry>,
    pub pool: PoolExhaustionSummary,
}
