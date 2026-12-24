use crate::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AuthProbeResult, CeremonyId,
    CommercialLeaseOutcome, DoorEpoch, ObservationId, OnboardingChallenge, OnboardingMethod,
    ProfileAdminStatus, ProfileQuotaHealth, ProjectionError, ProjectionReport,
    ProviderPolicyDescriptor, QuotaRunRateObservation, WeeklyQuotaFloorBps,
};
use workspace_ids::SessionRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AdapterPortError {
    #[error("account operation unsupported")]
    NotSupported,
    #[error("account operation unavailable")]
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    Create,
    RestorePinned { session: SessionRef },
}

pub trait HarnessAccountAdapter {
    type LaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind;
    fn policy(&self) -> ProviderPolicyDescriptor;
    fn onboarding_methods(
        &self,
    ) -> impl Future<Output = Result<Vec<OnboardingMethod>, AdapterPortError>> + Send;
    fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> impl Future<Output = Result<OnboardingChallenge, AdapterPortError>> + Send;
    fn probe_auth(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<AuthProbeResult, AdapterPortError>> + Send;
    fn probe_quota(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<ProfileQuotaHealth, AdapterPortError>> + Send;
    fn launch_spec(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> impl Future<Output = Result<Self::LaunchSpec, AdapterPortError>> + Send;
    fn project_extensions(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> impl Future<Output = Result<ProjectionReport, AdapterPortError>> + Send;
}

pub trait EpochBoundAppServerLiveness {
    fn expected_epoch(&self) -> DoorEpoch;
    fn is_alive(&self) -> bool;
}

pub trait AccountProfileStorePort {
    fn list_profiles(
        &self,
        harness: AccountHarnessKind,
    ) -> impl Future<Output = Result<Vec<AccountProfile>, AdapterPortError>> + Send;
    fn set_admin_status(
        &self,
        id: AccountProfileId,
        status: ProfileAdminStatus,
        updated_at_ms: i64,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
    fn set_credit_usage_policy(
        &self,
        id: AccountProfileId,
        policy: crate::CreditUsagePolicy,
        updated_at_ms: i64,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
    fn set_weekly_floor(
        &self,
        id: AccountProfileId,
        floor: Option<WeeklyQuotaFloorBps>,
        updated_at_ms: i64,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
    fn record_run_rate_observation(
        &self,
        id: ObservationId,
        profile_id: AccountProfileId,
        obs: QuotaRunRateObservation,
        now_ms: i64,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
    fn prune_run_rate_observations(
        &self,
        older_than_ms: i64,
        limit: u32,
    ) -> impl Future<Output = Result<u64, AdapterPortError>> + Send;
    fn load_run_rate_observations(
        &self,
        profile_id: AccountProfileId,
        since_ms: i64,
    ) -> impl Future<Output = Result<Vec<QuotaRunRateObservation>, AdapterPortError>> + Send;
    fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> impl Future<Output = Result<Option<AccountProfile>, AdapterPortError>> + Send;
    fn save_profile(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<(), AdapterPortError>> + Send;
}

pub trait SessionPinStorePort {
    fn pinned_profile(
        &self,
        session: &SessionRef,
    ) -> impl Future<Output = Result<Option<AccountProfileId>, AdapterPortError>> + Send;
    /// Return the existing pin on contention. Never replace a different pin.
    fn pin_if_absent(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
    ) -> impl Future<Output = Result<AccountProfileId, AdapterPortError>> + Send;
    /// The harness whose sessions this session's endpoint runs. A session that is
    /// not this machine's, or whose endpoint holds no account sessions, is refused.
    fn session_harness(
        &self,
        session: &SessionRef,
    ) -> impl Future<Output = Result<AccountHarnessKind, AdapterPortError>> + Send;
}

pub trait AccountDirectoryLockPort {
    type Guard;
    fn lock_directory(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<Self::Guard, AdapterPortError>> + Send;
}

pub type CommercialLeaseFuture<'a> = std::pin::Pin<
    Box<dyn Future<Output = Result<CommercialLeaseOutcome, AdapterPortError>> + Send + 'a>,
>;

pub trait AccountCredentialCustodyPort: Send + Sync {
    fn acquire_commercial_lease<'a>(
        &'a self,
        profile: &'a AccountProfile,
    ) -> CommercialLeaseFuture<'a>;
}

pub trait WorkspaceExtensionProjectionPort {
    fn apply_bundle(
        &self,
        profile: AccountProfileId,
        revision: u64,
        digest: &str,
    ) -> impl Future<Output = Result<ProjectionReport, ProjectionError>> + Send;
}
