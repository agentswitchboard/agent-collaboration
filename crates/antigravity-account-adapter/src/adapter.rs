use crate::{
    AntigravityAdapterError as Error, AntigravityCliPort, AntigravityClock, AntigravityHomeManager,
    AntigravityLaunchSpec, AntigravityProfileHome, api_key,
    launch_spec::{
        AGY_FORCE_FILE_TOKEN_STORAGE_ENV, AntigravityCredentialSource, STRIPPED_LAUNCH_ENV,
        build_launch_spec,
    },
    map_agy_auth_status,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError, AuthProbeResult, CeremonyId, DoorEpoch,
    HarnessAccountAdapter, HarnessAuthMethod, LaunchMode, OnboardingChallenge, OnboardingMethod,
    PersonId, ProfileQuotaHealth, ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{CustodyStoreId, HarnessToken, SecretCustodyBackend};

pub struct AntigravityAccountAdapter<C> {
    homes: AntigravityHomeManager,
    cli: C,
    custody: Arc<dyn SecretCustodyBackend>,
    custody_store: CustodyStoreId,
    clock: Arc<dyn AntigravityClock>,
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub(super) fn check_profile(profile: &AccountProfile) -> Result<(), Error> {
    if profile.harness != AccountHarnessKind::Antigravity {
        return Err(Error::WrongHarness);
    }
    if profile.auth_method == HarnessAuthMethod::SetupToken {
        return Err(Error::AuthMethodMismatch);
    }
    Ok(())
}

fn check_api_key_profile(profile: &AccountProfile) -> Result<(), Error> {
    check_profile(profile)?;
    if profile.auth_method != HarnessAuthMethod::ApiKey {
        return Err(Error::AuthMethodMismatch);
    }
    Ok(())
}

impl AntigravityAccountAdapter<crate::NativeAntigravityCli> {
    /// The startup worker and all subsequent probes must use the same executable.
    pub fn bind_provider_executable(&self, path: PathBuf) -> Result<(), Error> {
        self.cli.bind_executable(path)
    }
}

impl<C> AntigravityAccountAdapter<C>
where
    C: AntigravityCliPort,
{
    pub fn new(
        homes: AntigravityHomeManager,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        clock: Arc<dyn AntigravityClock>,
    ) -> Self {
        Self {
            homes,
            cli,
            custody,
            custody_store,
            clock,
        }
    }

    /// Compose over the Router's state root. The adapter owns its home manager, so
    /// callers never create or locate an Antigravity home themselves.
    pub fn for_router_root(
        router_root: &Path,
        default_gemini_dir: PathBuf,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        clock: Arc<dyn AntigravityClock>,
    ) -> Result<Self, Error> {
        let homes = AntigravityHomeManager::for_router_root(router_root, default_gemini_dir)?;
        Ok(Self::new(homes, cli, custody, custody_store, clock))
    }

    pub fn homes(&self) -> &AntigravityHomeManager {
        &self.homes
    }

    /// Prepare the isolated home and outbound rule without disturbing a running worker.
    pub async fn prepare_door(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        check_profile(profile)?;
        let homes = self.homes.clone();
        let profile = profile.clone();
        tokio::task::spawn_blocking(move || homes.prepare_profile_home(&profile))
            .await
            .map_err(|_| Error::DoorUnavailable)?
    }

    async fn custody<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&dyn SecretCustodyBackend, CustodyStoreId) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Result<T, Error> {
        let custody = self.custody.clone();
        let store = self.custody_store;
        tokio::task::spawn_blocking(move || operation(custody.as_ref(), store))
            .await
            .map_err(|_| Error::DoorUnavailable)?
    }

    pub async fn seal_gemini_api_key(
        &self,
        profile: &AccountProfile,
        key: &HarnessToken,
    ) -> Result<(), Error> {
        check_api_key_profile(profile)?;
        let id = profile.profile_id;
        let key = HarnessToken::copy_from(key.expose_secret()).ok_or(Error::Custody(
            switchboard_credential_custody::CustodyError::InvalidSecret,
        ))?;
        self.custody(move |custody, store| api_key::seal(custody, store, id, &key))
            .await
    }

    pub async fn delete_gemini_api_key(&self, profile: &AccountProfile) -> Result<bool, Error> {
        check_api_key_profile(profile)?;
        let id = profile.profile_id;
        self.custody(move |custody, _| api_key::delete(custody, id))
            .await
    }

    async fn credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityCredentialSource, Error> {
        match profile.auth_method {
            HarnessAuthMethod::OAuth => Ok(AntigravityCredentialSource::OAuth),
            HarnessAuthMethod::ApiKey => {
                let id = profile.profile_id;
                let key = self
                    .custody(move |backend, store| api_key::load(backend, store, id))
                    .await?
                    .ok_or(Error::MissingApiKey)?;
                Ok(AntigravityCredentialSource::ApiKey(Arc::new(key)))
            }
            HarnessAuthMethod::SetupToken => Err(Error::AuthMethodMismatch),
        }
    }

    pub(crate) async fn launch_prepared(
        &self,
        profile: &AccountProfile,
        home: &AntigravityProfileHome,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<AntigravityLaunchSpec, Error> {
        if home.profile_id != profile.profile_id {
            return Err(Error::DoorUnavailable);
        }
        let source = self.credentials(profile).await?;
        build_launch_spec(home, epoch, mode, source)
    }

    pub async fn probe_auth_status(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, Error> {
        let home = self.prepare_door(profile).await?;
        self.probe_prepared_auth(profile, &home).await
    }

    pub(crate) async fn probe_prepared_auth(
        &self,
        profile: &AccountProfile,
        home: &AntigravityProfileHome,
    ) -> Result<AuthProbeResult, Error> {
        let source = match self.credentials(profile).await {
            Ok(source) => source,
            Err(Error::MissingApiKey) => return Ok(AuthProbeResult::SignedOut),
            Err(error) => return Err(error),
        };
        let signed_in_as = self
            .cli
            .probe_auth_status(&home.probe_home(), source.api_key())
            .await?;
        map_agy_auth_status(signed_in_as.as_deref(), profile)
    }
}

impl<C: AntigravityCliPort> HarnessAccountAdapter for AntigravityAccountAdapter<C> {
    type LaunchSpec = AntigravityLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Antigravity
    }
    /// Many profiles per provider, each with its own `agy usage` windows and sticky pins.
    fn policy(&self) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            supports_quota_telemetry: true,
            supports_device_code_onboarding: false,
            supports_extension_projection: true,
        }
    }
    fn onboarding_methods(
        &self,
    ) -> impl Future<Output = Result<Vec<OnboardingMethod>, AdapterPortError>> + Send {
        std::future::ready(Ok(vec![
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey,
        ]))
    }
    async fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        _ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        check_profile(profile)?;
        match (profile.auth_method, method) {
            (HarnessAuthMethod::OAuth, OnboardingMethod::BrowserCodePaste) => {
                let home = self.prepare_door(profile).await?;
                let unset = STRIPPED_LAUNCH_ENV
                    .map(|name| format!("-u {name}"))
                    .join(" ");
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "env {unset} {AGY_FORCE_FILE_TOKEN_STORAGE_ENV}=1 agy acp --login --gemini-dir {} --app-data-dir app-data",
                        shell_quote(&home.gemini_dir.to_string_lossy())
                    ),
                })
            }
            (HarnessAuthMethod::ApiKey, OnboardingMethod::NativeApiKey) => {
                self.prepare_door(profile).await?;
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "Seal a Gemini API key for profile {} in Router custody for ACP authentication",
                        String::from(profile.profile_id)
                    ),
                })
            }
            (HarnessAuthMethod::OAuth, OnboardingMethod::NativeApiKey)
            | (HarnessAuthMethod::ApiKey, OnboardingMethod::BrowserCodePaste)
            | (
                HarnessAuthMethod::SetupToken,
                OnboardingMethod::NativeApiKey | OnboardingMethod::BrowserCodePaste,
            )
            | (_, OnboardingMethod::DeviceCode | OnboardingMethod::SetupToken) => {
                Err(AdapterPortError::NotSupported)
            }
        }
    }
    async fn probe_auth(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, AdapterPortError> {
        self.probe_auth_status(profile).await.map_err(Into::into)
    }
    async fn probe_quota(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        let home = self.prepare_door(profile).await?;
        let source = self.credentials(profile).await?;
        Ok(self
            .cli
            .probe_quota(&home.probe_home(), source.api_key(), self.clock.now_ms())
            .await?)
    }

    async fn launch_spec(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        if &profile.owner_person_id != requester {
            return Err(Error::OwnerMismatch.into());
        }
        let home = self.prepare_door(profile).await?;
        self.launch_prepared(profile, &home, epoch, mode)
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "adapter_test.rs"]
pub(crate) mod tests;

impl AntigravityAccountAdapter<crate::NativeAntigravityCli> {
    async fn retry_busy<T, F: Future<Output = Result<T, Error>>>(
        &self,
        attempt: impl FnMut() -> F,
    ) -> Result<T, Error> {
        switchboard_account_contracts::retry_profile_lock(
            attempt,
            |error| matches!(error, Error::DirectoryLockBusy),
            || self.clock.now_ms(),
            |delay| self.clock.sleep_for(delay),
        )
        .await
    }
    pub async fn start_browser_login(
        &self,
        profile: &AccountProfile,
    ) -> Result<crate::AntigravityBrowserLogin, Error> {
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::AuthMethodMismatch);
        }
        let home = self.retry_busy(|| self.prepare_door(profile)).await?;
        self.cli.browser_login(&home).await
    }
    pub async fn confirm_sign_in(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, Error> {
        self.retry_busy(|| self.probe_auth_status(profile)).await
    }

    pub async fn discard_new_profile(
        &self,
        profile: &AccountProfile,
        store: &impl switchboard_account_contracts::AccountProfileStorePort,
    ) -> Result<(), Error> {
        check_profile(profile)?;
        let guard = self
            .retry_busy(|| async { self.homes.acquire_lock(profile) })
            .await?;
        if store
            .load_profile(profile.profile_id)
            .await
            .map_err(|_| Error::DoorUnavailable)?
            .is_some()
        {
            return Err(Error::InvalidProfileDirectory {
                reason: "profile already saved",
            });
        }

        let id = profile.profile_id;
        self.custody(move |backend, _| {
            backend.delete_secret(
                &switchboard_credential_custody::CustodyAccountKey::harness_token(id),
            )?;
            Ok(())
        })
        .await?;
        self.homes.remove_profile_home(profile, &guard)
    }
    pub async fn sign_in_with_credential(
        &self,
        profile: &AccountProfile,
        token: &HarnessToken,
    ) -> Result<switchboard_credential_custody::SealedTokenRestore, Error> {
        check_api_key_profile(profile)?;
        let guard = self
            .retry_busy(|| async { self.homes.acquire_lock(profile) })
            .await?;
        let id = profile.profile_id;
        let backend = self.custody.clone();
        let token = HarnessToken::copy_from(token.expose_secret()).ok_or(Error::Custody(
            switchboard_credential_custody::CustodyError::InvalidSecret,
        ))?;

        self.custody(move |storage, store| {
            let _guard = guard;
            let restore = switchboard_credential_custody::SealedTokenRestore::capture(backend, id)?;
            api_key::seal(storage, store, id, &token)?;
            api_key::load(storage, store, id)?.ok_or(Error::MissingApiKey)?;
            Ok(restore)
        })
        .await
    }
}
