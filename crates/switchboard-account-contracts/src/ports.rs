use crate::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AuthProbeResult, CeremonyId,
    CommercialLeaseOutcome, DoorEpoch, OnboardingChallenge, OnboardingMethod, ProfileQuotaHealth,
    ProjectionError, ProjectionReport, ProviderPolicyDescriptor,
};
use workspace_ids::SessionRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AdapterPortError {
    #[error("account operation unsupported")]
    NotSupported,
    #[error("account operation unavailable")]
    Unavailable,
}

pub trait HarnessAccountAdapter {
    type LaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind;
    fn policy(&self) -> ProviderPolicyDescriptor;
    fn onboarding_methods(&self) -> Result<Vec<OnboardingMethod>, AdapterPortError>;
    fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError>;
    fn probe_auth(&self, profile: &AccountProfile) -> Result<AuthProbeResult, AdapterPortError>;
    fn probe_quota(&self, profile: &AccountProfile)
    -> Result<ProfileQuotaHealth, AdapterPortError>;
    fn launch_spec(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
    ) -> Result<Self::LaunchSpec, AdapterPortError>;
    fn project_extensions(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, AdapterPortError>;
}

pub trait EpochBoundAppServerLiveness {
    fn expected_epoch(&self) -> DoorEpoch;
    fn is_alive(&self) -> bool;
}

pub trait AccountProfileStorePort {
    fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, AdapterPortError>;
    fn save_profile(&self, profile: &AccountProfile) -> Result<(), AdapterPortError>;
}

pub trait SessionPinStorePort {
    fn pinned_profile(
        &self,
        session: &SessionRef,
    ) -> Result<Option<AccountProfileId>, AdapterPortError>;
    /// Return the existing pin on contention. Never replace a different pin.
    fn pin_if_absent(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
    ) -> Result<AccountProfileId, AdapterPortError>;
}

pub trait AccountDirectoryLockPort {
    type Guard;
    fn lock_directory(&self, profile: &AccountProfile) -> Result<Self::Guard, AdapterPortError>;
}

pub trait AccountCredentialCustodyPort {
    fn acquire_commercial_lease(
        &self,
        profile: &AccountProfile,
    ) -> Result<CommercialLeaseOutcome, AdapterPortError>;
}

pub trait WorkspaceExtensionProjectionPort {
    fn apply_bundle(
        &self,
        profile: AccountProfileId,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, ProjectionError>;
}
