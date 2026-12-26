use crate::{PoolRequest, WorkspaceResults};
use futures_util::future::BoxFuture;
use switchboard_account_contracts::{
    AccountPoolStatusSnapshot, AccountProfile, CeremonyId, LocalPrincipalDigest, OnboardingMethod,
};
use switchboard_account_store::AccountStore;
use switchboard_credential_custody::{OnboardingSecretPlaintext, SealedTokenRestore};
use tokio_util::sync::CancellationToken;
use workspace_ids::{MachineId, PersonId};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    UnsupportedHarness,
    UnsupportedMethod,
    Missing,
    MethodMismatch,
    Retired,
    Busy,
    Label,
    Start,
    Rejected,
    Unconfirmed,
    Mismatch,
    Custody,
    Save,
    Sync,
}
impl Failure {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::UnsupportedHarness => "harness_not_supported",
            Self::UnsupportedMethod => "method_not_supported",
            Self::Missing => "profile_not_found",
            Self::MethodMismatch => "profile_method_mismatch",
            Self::Retired => "profile_retired",
            Self::Busy => "profile_busy",
            Self::Label => "label_in_use",
            Self::Start => "sign_in_start_failed",
            Self::Rejected => "sign_in_rejected",
            Self::Unconfirmed => "sign_in_not_confirmed",
            Self::Mismatch => "principal_mismatch",
            Self::Custody => "credential_store_unavailable",
            Self::Save => "profile_save_failed",
            Self::Sync => "profile_sync_failed",
        }
    }
}

pub enum SignInPrompt {
    Device {
        uri: String,
        code: Zeroizing<String>,
    },
    Browser(String),
    Credential,
}
pub struct SignInResult {
    pub principal: LocalPrincipalDigest,
    pub restore: Option<SealedTokenRestore>,
    /// Acquire after verification admits the save. Expiry can no longer
    /// cancel it while another updater owns the profile.
    pub save_guard: BoxFuture<
        'static,
        Result<Option<switchboard_account_profile_lock::ProfileSaveGuard>, Failure>,
    >,
}
pub trait SignInSession: Send {
    fn finish(
        self: Box<Self>,
        secret: Option<OnboardingSecretPlaintext>,
        stop: CancellationToken,
    ) -> BoxFuture<'static, Result<SignInResult, Failure>>;
    fn cancel(self: Box<Self>) -> BoxFuture<'static, ()>;
}

pub type Started = Result<(SignInPrompt, Box<dyn SignInSession>), Failure>;
pub trait ProfileSignIn: Send + Sync {
    fn store(&self) -> &AccountStore;
    fn mark_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure>;
    fn clear_new_sign_in(&self, profile: &AccountProfile) -> Result<(), Failure>;
    fn sign_in_saved<'a>(&'a self, _profile: &'a AccountProfile) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    fn snapshot<'a>(
        &'a self,
        request: PoolRequest<'a>,
        refresh: bool,
    ) -> BoxFuture<'a, Result<AccountPoolStatusSnapshot, Failure>>;
    fn start(
        &self,
        profile: AccountProfile,
        method: OnboardingMethod,
        id: CeremonyId,
    ) -> BoxFuture<'static, Started>;
    fn discard(&self, profile: AccountProfile) -> BoxFuture<'static, Result<(), Failure>>;
    fn sync(
        &self,
        profile: AccountProfile,
    ) -> BoxFuture<'static, Result<WorkspaceResults, Failure>>;
}

pub struct AccountEnrollment {
    pub machine: MachineId,
    pub owner: PersonId,
    pub organization_id: String,
    pub enrollment_id: String,
}
