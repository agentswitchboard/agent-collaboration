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
}

pub trait AccountDirectoryLockPort {
    type Guard;
    fn lock_directory(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<Self::Guard, AdapterPortError>> + Send;
}

pub trait AccountCredentialCustodyPort {
    fn acquire_commercial_lease(
        &self,
        profile: &AccountProfile,
    ) -> impl Future<Output = Result<CommercialLeaseOutcome, AdapterPortError>> + Send;
}

pub trait WorkspaceExtensionProjectionPort {
    fn apply_bundle(
        &self,
        profile: AccountProfileId,
        revision: u64,
        digest: &str,
    ) -> impl Future<Output = Result<ProjectionReport, ProjectionError>> + Send;
}

/// One opened store may serve the controller and the session pin check alike.
impl<T: AccountProfileStorePort + Send + Sync> AccountProfileStorePort for std::sync::Arc<T> {
    async fn list_profiles(
        &self,
        harness: AccountHarnessKind,
    ) -> Result<Vec<AccountProfile>, AdapterPortError> {
        self.as_ref().list_profiles(harness).await
    }
    async fn set_admin_status(
        &self,
        id: AccountProfileId,
        status: ProfileAdminStatus,
        updated_at_ms: i64,
    ) -> Result<(), AdapterPortError> {
        self.as_ref()
            .set_admin_status(id, status, updated_at_ms)
            .await
    }
    async fn set_weekly_floor(
        &self,
        id: AccountProfileId,
        floor: Option<WeeklyQuotaFloorBps>,
        updated_at_ms: i64,
    ) -> Result<(), AdapterPortError> {
        self.as_ref()
            .set_weekly_floor(id, floor, updated_at_ms)
            .await
    }
    async fn record_run_rate_observation(
        &self,
        id: ObservationId,
        profile_id: AccountProfileId,
        obs: QuotaRunRateObservation,
        now_ms: i64,
    ) -> Result<(), AdapterPortError> {
        self.as_ref()
            .record_run_rate_observation(id, profile_id, obs, now_ms)
            .await
    }
    async fn prune_run_rate_observations(
        &self,
        older_than_ms: i64,
        limit: u32,
    ) -> Result<u64, AdapterPortError> {
        self.as_ref()
            .prune_run_rate_observations(older_than_ms, limit)
            .await
    }
    async fn load_run_rate_observations(
        &self,
        profile_id: AccountProfileId,
        since_ms: i64,
    ) -> Result<Vec<QuotaRunRateObservation>, AdapterPortError> {
        self.as_ref()
            .load_run_rate_observations(profile_id, since_ms)
            .await
    }
    async fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, AdapterPortError> {
        self.as_ref().load_profile(id).await
    }
    async fn save_profile(&self, profile: &AccountProfile) -> Result<(), AdapterPortError> {
        self.as_ref().save_profile(profile).await
    }
}
