use crate::{
    ClaudeAdapterError as Error, ClaudeCliPort, ClaudeHomeManager, ClaudeLaunchAuth,
    ClaudeLaunchSpec, ClaudeProfileHome,
    api_key::API_KEY,
    launch_spec::build_launch_spec,
    map_auth_status,
    sealed_credential::{self, ClaudeCredentialKind},
    setup_token::SETUP_TOKEN,
};
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError, AuthProbeResult, DoorEpoch,
    HarnessAccountAdapter, HarnessAuthMethod, LaunchMode, OnboardingMethod, PersonId,
    ProfileQuotaHealth, ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{
    CustodyError, CustodyStoreId, HarnessToken, SecretCustodyBackend,
};

pub struct ClaudeAccountAdapter<C> {
    homes: ClaudeHomeManager,
    cli: C,
    custody: Arc<dyn SecretCustodyBackend>,
    custody_store: CustodyStoreId,
    clock: Arc<dyn RuntimeClock>,
}

fn check_profile(profile: &AccountProfile) -> Result<(), Error> {
    if profile.harness != AccountHarnessKind::Claude {
        return Err(Error::WrongHarness);
    }
    Ok(())
}

fn check_method(profile: &AccountProfile, method: HarnessAuthMethod) -> Result<(), Error> {
    check_profile(profile)?;
    if profile.auth_method != method {
        return Err(Error::AuthMethodMismatch);
    }
    Ok(())
}

impl<C: ClaudeCliPort> ClaudeAccountAdapter<C> {
    pub fn new(
        homes: ClaudeHomeManager,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        clock: Arc<dyn RuntimeClock>,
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
    /// callers never create or locate a Claude configuration directory themselves.
    pub fn for_router_root(
        router_root: &Path,
        default_claude_home: PathBuf,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, Error> {
        let homes = ClaudeHomeManager::for_router_root(router_root, default_claude_home)?;
        Ok(Self::new(homes, cli, custody, custody_store, clock))
    }

    /// The running Router, for the profiles that this adapter compiles.
    #[must_use]
    pub fn with_router(
        mut self,
        router: Option<switchboard_harness_baseline::RouterEndpoints>,
    ) -> Self {
        self.homes = self.homes.with_router(router);
        self
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    /// Create or verify the profile's isolated directory. Only this crate creates it.
    pub async fn wait_for_dispatch(&self, profile: &AccountProfile) -> Result<(), Error> {
        check_profile(profile)?;
        self.homes
            .locks
            .acquire(
                profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                || async { self.homes.acquire_lock(profile) },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| self.clock.sleep_for(delay),
            )
            .await
            .map(drop)
    }

    pub async fn prepare_for_launch(
        &self,
        profile: &AccountProfile,
    ) -> Result<ClaudeProfileHome, Error> {
        check_profile(profile)?;
        Ok(self
            .homes
            .sync_profile_with_retry(
                profile,
                switchboard_account_contracts::WaitEnd::OneMinute,
                self.clock.as_ref(),
            )
            .await?
            .home)
    }

    pub async fn prepare_door(&self, profile: &AccountProfile) -> Result<ClaudeProfileHome, Error> {
        check_profile(profile)?;
        Ok(self
            .homes
            .sync_profile_with_retry(
                profile,
                switchboard_account_profile_lock::ProfileLocks::probe_wait_end(),
                self.clock.as_ref(),
            )
            .await?
            .home)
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

    async fn seal_credential(
        &self,
        profile: &AccountProfile,
        kind: ClaudeCredentialKind,
        token: &HarnessToken,
    ) -> Result<(), Error> {
        let id = profile.profile_id;
        let token = HarnessToken::copy_from(token.expose_secret())
            .ok_or(Error::Custody(CustodyError::InvalidSecret))?;
        self.custody(move |custody, store| kind.seal(custody, store, id, &token))
            .await
    }

    pub async fn seal_setup_token(
        &self,
        profile: &AccountProfile,
        token: &HarnessToken,
    ) -> Result<(), Error> {
        check_method(profile, HarnessAuthMethod::SetupToken)?;
        self.seal_credential(profile, SETUP_TOKEN, token).await
    }

    pub async fn seal_api_key(
        &self,
        profile: &AccountProfile,
        key: &HarnessToken,
    ) -> Result<(), Error> {
        check_method(profile, HarnessAuthMethod::ApiKey)?;
        self.seal_credential(profile, API_KEY, key).await
    }

    pub async fn delete_setup_token(&self, profile: &AccountProfile) -> Result<bool, Error> {
        check_method(profile, HarnessAuthMethod::SetupToken)?;
        self.delete_credential(profile).await
    }

    pub async fn delete_api_key(&self, profile: &AccountProfile) -> Result<bool, Error> {
        check_method(profile, HarnessAuthMethod::ApiKey)?;
        self.delete_credential(profile).await
    }

    async fn delete_credential(&self, profile: &AccountProfile) -> Result<bool, Error> {
        let id = profile.profile_id;
        self.custody(move |custody, _| sealed_credential::delete(custody, id))
            .await
    }

    async fn profile_auth(&self, profile: &AccountProfile) -> Result<ClaudeLaunchAuth, Error> {
        let id = profile.profile_id;
        let auth = match profile.auth_method {
            HarnessAuthMethod::OAuth => ClaudeLaunchAuth::OAuth,
            HarnessAuthMethod::SetupToken => ClaudeLaunchAuth::SetupToken(
                self.custody(move |backend, store| SETUP_TOKEN.load(backend, store, id))
                    .await?,
            ),
            HarnessAuthMethod::ApiKey => ClaudeLaunchAuth::ApiKey(
                self.custody(move |backend, store| API_KEY.load(backend, store, id))
                    .await?,
            ),
        };
        Ok(auth)
    }

    pub(crate) async fn prepare_for_requester(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
    ) -> Result<ClaudeProfileHome, Error> {
        if &profile.owner_person_id != requester {
            return Err(Error::OwnerMismatch);
        }
        self.prepare_for_launch(profile).await
    }

    pub(crate) async fn launch_for_prepared_home(
        &self,
        profile: &AccountProfile,
        home: &ClaudeProfileHome,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, Error> {
        if profile.profile_id != home.profile_id {
            return Err(Error::ConfigDirectoryMismatch);
        }
        build_launch_spec(home, epoch, mode, self.profile_auth(profile).await?)
    }

    pub async fn probe_auth_status(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, Error> {
        let home = self.prepare_door(profile).await?;
        let auth = match self.profile_auth(profile).await {
            Ok(auth) => auth,
            Err(Error::MissingCredential) => return Ok(AuthProbeResult::SignedOut),
            Err(error) => return Err(error),
        };
        let status = self.cli.probe_auth_status(&home.config_dir, &auth).await?;
        status.check_config_directory(&home.config_dir)?;
        map_auth_status(
            &status,
            profile.local_principal_digest.as_ref(),
            profile.principal_slot_id,
            self.now_ms(),
        )
    }
}

impl<C: ClaudeCliPort> HarnessAccountAdapter for ClaudeAccountAdapter<C> {
    type LaunchSpec = ClaudeLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Claude
    }
    /// Many profiles per provider, each with its own quota windows and sticky pins.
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
            OnboardingMethod::SetupToken,
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey,
        ]))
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
        let credentials = self.profile_auth(profile).await?;
        Ok(self.cli.probe_quota(&home.config_dir, &credentials).await?)
    }
    async fn launch_spec(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        let home = self.prepare_for_requester(profile, requester).await?;
        self.launch_for_prepared_home(profile, &home, epoch, mode)
            .await
            .map_err(Into::into)
    }
}

impl<C> ClaudeAccountAdapter<C> {
    pub fn workspace_plugin_paths(
        &self,
        workspace_id: &workspace_ids::WorkspaceId,
    ) -> Result<Vec<PathBuf>, Error> {
        self.homes.workspace_plugin_paths(workspace_id)
    }
}

impl ClaudeAccountAdapter<crate::NativeClaudeCli> {
    async fn lock_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<
        (
            crate::ClaudeDirectoryLockGuard,
            tokio::sync::OwnedMutexGuard<()>,
        ),
        Error,
    > {
        self.homes
            .locks
            .acquire(
                profile,
                switchboard_account_contracts::WaitEnd::UntilFree,
                || async { self.homes.acquire_lock(profile) },
                |error| matches!(error, Error::DirectoryLockBusy),
                |delay| self.clock.sleep_for(delay),
            )
            .await
    }
    pub fn homes(&self) -> &ClaudeHomeManager {
        &self.homes
    }

    pub async fn start_browser_login(
        &self,
        profile: &AccountProfile,
    ) -> Result<crate::ClaudeBrowserLogin, Error> {
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::AuthMethodMismatch);
        }
        let home = self.prepare_for_launch(profile).await?;
        self.cli.browser_login(&home).await
    }
    pub async fn lock_verified_profile(
        &self,
        profile: &AccountProfile,
    ) -> Result<switchboard_account_profile_lock::ProfileSaveGuard, Error> {
        let (file, queue) = self.lock_profile(profile).await?;
        Ok(file.into_save_guard(queue))
    }

    /// Retry interrupted logout before accepting new sign-ins. A failed lookup
    /// and a busy or unverified directory both leave the folder untouched.
    pub async fn retry_unsaved_logouts<F: Future<Output = Result<bool, AdapterPortError>>>(
        &self,
        referenced: impl Fn(switchboard_account_contracts::AccountProfileId) -> F,
    ) -> Result<(), Error> {
        let mut failed = false;
        for id in self.homes.recovery_candidates()? {
            let retry = async {
                if referenced(id).await.map_err(|_| Error::DoorUnavailable)? {
                    return self.homes.clear_unsaved_sign_in(id);
                }
                let (home, guard) = self.homes.recover_home(id)?;
                if referenced(id).await.map_err(|_| Error::DoorUnavailable)? {
                    return self.homes.clear_unsaved_sign_in(id);
                }
                self.cli.logout(&home).await?;
                if referenced(id).await.map_err(|_| Error::DoorUnavailable)? {
                    return self.homes.clear_unsaved_sign_in(id);
                }
                self.custody(move |backend, _| {
                    backend.delete_secret(
                        &switchboard_credential_custody::CustodyAccountKey::harness_token(id),
                    )?;
                    Ok(())
                })
                .await?;
                self.homes.remove_recovered_home(&home, &guard)
            }
            .await;
            failed |= retry.is_err();
        }
        if failed {
            Err(Error::DoorUnavailable)
        } else {
            Ok(())
        }
    }

    pub async fn discard_new_profile(
        &self,
        profile: &AccountProfile,
        store: &impl switchboard_account_contracts::AccountProfileStorePort,
    ) -> Result<(), Error> {
        check_profile(profile)?;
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
        if profile.auth_method == HarnessAuthMethod::OAuth {
            self.cli.logout(&self.homes.home_paths(profile)?).await?;
        }
        let (guard, _local) = self.lock_profile(profile).await?;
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
        check_profile(profile)?;
        let (guard, _local) = self.lock_profile(profile).await?;
        let id = profile.profile_id;
        let backend = self.custody.clone();
        let token = HarnessToken::copy_from(token.expose_secret()).ok_or(Error::Custody(
            switchboard_credential_custody::CustodyError::InvalidSecret,
        ))?;
        let kind = match profile.auth_method {
            HarnessAuthMethod::SetupToken => SETUP_TOKEN,
            HarnessAuthMethod::ApiKey => API_KEY,
            HarnessAuthMethod::OAuth => return Err(Error::AuthMethodMismatch),
        };
        self.custody(move |storage, store| {
            let _guard = guard;
            let restore = switchboard_credential_custody::SealedTokenRestore::capture(backend, id)?;
            kind.seal(storage, store, id, &token)?;
            kind.load(storage, store, id)?;
            Ok(restore)
        })
        .await
    }
}

#[cfg(test)]
#[path = "discard_test.rs"]
mod discard_tests;
#[cfg(test)]
#[path = "adapter_test.rs"]
mod tests;
