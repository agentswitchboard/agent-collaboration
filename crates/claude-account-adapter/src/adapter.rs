use crate::{
    ClaudeAdapterError as Error, ClaudeCliPort, ClaudeCredentialSource, ClaudeHomeManager,
    ClaudeLaunchSpec, ClaudeProfileHome, CommercialDeliveryKind,
    launch_spec::{
        ANTHROPIC_AUTH_TOKEN_ENV, ANTHROPIC_BASE_URL_ENV, CLAUDE_CODE_OAUTH_TOKEN_ENV,
        build_launch_spec,
    },
    map_auth_status, setup_token,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AdapterPortError,
    AuthProbeResult, CeremonyId, CommercialCredentialDelivery, CommercialLeaseOutcome,
    CredentialClass, DoorEpoch, HarnessAccountAdapter, LaunchMode, LocalPrincipalDigest,
    OnboardingChallenge, OnboardingMethod, PersonId, PrincipalSlotId, ProfileHomeKind,
    ProfileQuotaHealth, ProjectionReport, ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{CustodyStoreId, HarnessToken, SecretCustodyBackend};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

type Credentials = Vec<(String, Zeroizing<String>)>;

/// Claude accounts: isolated homes, personal setup tokens in local custody and
/// commercial credentials only through the vault seam.
pub struct ClaudeAccountAdapter<C, V> {
    homes: ClaudeHomeManager,
    cli: C,
    /// Keychain on macOS, a sealed file store on Linux, chosen by the composition root.
    custody: Arc<dyn SecretCustodyBackend>,
    custody_store: CustodyStoreId,
    read_slots: Arc<Semaphore>,
    vault: V,
    clock: Arc<dyn RuntimeClock>,
    expected: BTreeMap<PrincipalSlotId, LocalPrincipalDigest>,
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn check_profile(profile: &AccountProfile) -> Result<(), Error> {
    if profile.harness != AccountHarnessKind::Claude {
        return Err(Error::WrongHarness);
    }
    match profile.home {
        ProfileHomeKind::DefaultHome => Err(Error::DefaultHomeProtected),
        ProfileHomeKind::ManagedIsolated => Ok(()),
    }
}

fn delivery_credentials(
    delivery: CommercialCredentialDelivery,
) -> (CommercialDeliveryKind, Credentials) {
    let copy = |vars: &[(String, String)]| -> Credentials {
        vars.iter()
            .map(|(name, value)| (name.clone(), Zeroizing::new(value.clone())))
            .collect()
    };
    match delivery {
        CommercialCredentialDelivery::GatewayBearerLease {
            endpoint_url,
            bearer_token,
            renewal_hook: _,
        } => (
            CommercialDeliveryKind::GatewayBearer,
            vec![
                (
                    ANTHROPIC_BASE_URL_ENV.to_owned(),
                    Zeroizing::new(endpoint_url),
                ),
                (ANTHROPIC_AUTH_TOKEN_ENV.to_owned(), bearer_token),
            ],
        ),
        CommercialCredentialDelivery::ShortLivedCloudStsLease {
            env_vars,
            renewal_hook: _,
        } => (CommercialDeliveryKind::ShortLivedCloudSts, copy(&env_vars)),
        CommercialCredentialDelivery::DirectApiKeyLease { env_vars } => {
            (CommercialDeliveryKind::DirectApiKey, copy(&env_vars))
        }
    }
}

impl<C, V> ClaudeAccountAdapter<C, V>
where
    C: ClaudeCliPort,
    V: AccountCredentialCustodyPort + Send + Sync,
{
    pub fn new(
        homes: ClaudeHomeManager,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        vault: V,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            homes,
            cli,
            custody,
            custody_store,
            read_slots: Arc::new(Semaphore::new(2)),
            vault,
            clock,
            expected: BTreeMap::new(),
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
        vault: V,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, Error> {
        let homes = ClaudeHomeManager::for_router_root(router_root, default_claude_home)?;
        Ok(Self::new(homes, cli, custody, custody_store, vault, clock))
    }

    pub fn set_expected_principal(&mut self, slot: PrincipalSlotId, digest: LocalPrincipalDigest) {
        self.expected.insert(slot, digest);
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    /// Create or verify the profile's isolated directory. Only this crate creates it.
    pub async fn prepare_door(&self, profile: &AccountProfile) -> Result<ClaudeProfileHome, Error> {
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

    // Dropping the wait cannot stop an OS read. The blocking worker owns its slot
    // until it returns. Writes await completion because a late write still takes effect.
    async fn custody_read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&dyn SecretCustodyBackend, CustodyStoreId) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Result<T, Error> {
        router_clock::timeout(self.clock.as_ref(), Duration::from_secs(5), async {
            let permit = self
                .read_slots
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| Error::DoorUnavailable)?;
            self.custody(move |backend, store| {
                let _permit = permit;
                read(backend, store)
            })
            .await
        })
        .await
        .map_err(|_| Error::KeychainTimedOut)?
    }

    /// Seal an official `claude setup-token` for a personal profile. Commercial
    /// credentials never enter local custody.
    pub async fn seal_setup_token(
        &self,
        profile: &AccountProfile,
        token: &HarnessToken,
    ) -> Result<(), Error> {
        check_profile(profile)?;
        if !matches!(profile.credential, CredentialClass::Personal { .. }) {
            return Err(Error::CredentialClassMismatch);
        }
        let id = profile.profile_id;
        let token = HarnessToken::copy_from(token.expose_secret()).ok_or(Error::Custody(
            switchboard_credential_custody::CustodyError::InvalidSecret,
        ))?;
        self.custody(move |custody, store| setup_token::seal(custody, store, id, &token))
            .await
    }

    pub async fn delete_setup_token(&self, profile: &AccountProfile) -> Result<bool, Error> {
        check_profile(profile)?;
        let id = profile.profile_id;
        self.custody(move |custody, _| setup_token::delete(custody, id))
            .await
    }

    async fn personal_credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ClaudeCredentialSource, Credentials), Error> {
        let id = profile.profile_id;
        let token = self
            .custody_read(move |custody, store| setup_token::load(custody, store, id))
            .await?;
        Ok(match token {
            Some(token) => (
                ClaudeCredentialSource::PersonalSetupToken,
                vec![(
                    CLAUDE_CODE_OAUTH_TOKEN_ENV.to_owned(),
                    Zeroizing::new(token.expose_secret().to_owned()),
                )],
            ),
            None => (ClaudeCredentialSource::PersonalLogin, Vec::new()),
        })
    }

    /// Only an unexpired active lease yields credentials. No ambient fallback exists.
    async fn commercial_credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ClaudeCredentialSource, Credentials), Error> {
        let outcome = self
            .vault
            .acquire_commercial_lease(profile)
            .await
            .map_err(|_| Error::VaultSeamUnavailable)?;
        match outcome {
            CommercialLeaseOutcome::HeldVaultSeamUnavailable => Err(Error::VaultSeamUnavailable),
            CommercialLeaseOutcome::AwaitingApproval { .. }
            | CommercialLeaseOutcome::Renewing { .. } => Err(Error::CommercialLeasePending),
            CommercialLeaseOutcome::Refused { .. } => Err(Error::CommercialLeaseRefused),
            CommercialLeaseOutcome::Active {
                lease_id,
                delivery,
                expires_at_ms,
            } => {
                if self.now_ms() >= expires_at_ms {
                    return Err(Error::CommercialLeaseExpired);
                }
                switchboard_account_contracts::validate_commercial_lease_for_harness(
                    &delivery,
                    AccountHarnessKind::Claude,
                )
                .map_err(|_| Error::InvalidLeaseVariable)?;
                let (kind, credentials) = delivery_credentials(delivery);
                Ok((
                    ClaudeCredentialSource::CommercialLease {
                        lease_id,
                        expires_at_ms,
                        delivery: kind,
                    },
                    credentials,
                ))
            }
        }
    }

    async fn credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ClaudeCredentialSource, Credentials), Error> {
        match &profile.credential {
            CredentialClass::Personal { .. } => self.personal_credentials(profile).await,
            CredentialClass::OrgCommercial { .. } => self.commercial_credentials(profile).await,
        }
    }

    /// The launch entry for a person. A personal profile serves only its owner.
    pub async fn launch_spec_for_requester(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, Error> {
        check_profile(profile)?;
        match &profile.credential {
            CredentialClass::Personal { owner_person_id } if owner_person_id != requester => {
                return Err(Error::CrossPersonForbidden);
            }
            CredentialClass::Personal { .. } | CredentialClass::OrgCommercial { .. } => {}
        }
        self.build(profile, epoch, mode).await
    }

    async fn build(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, Error> {
        let home = self.prepare_door(profile).await?;
        let (source, credentials) = self.credentials(profile).await?;
        build_launch_spec(&home, epoch, mode, source, credentials)
    }

    async fn probe_context(
        &self,
        profile: &AccountProfile,
    ) -> Result<(ClaudeProfileHome, Credentials), Error> {
        let home = self.prepare_door(profile).await?;
        let (_, credentials) = self.credentials(profile).await?;
        crate::launch_spec::validate_lease_env_entries(&credentials)?;
        Ok((home, credentials))
    }

    pub async fn probe_auth_status(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, Error> {
        check_profile(profile)?;
        let (home, credentials) = match self.probe_context(profile).await {
            Ok(context) => context,
            Err(
                Error::VaultSeamUnavailable
                | Error::CommercialLeasePending
                | Error::CommercialLeaseRefused
                | Error::CommercialLeaseExpired,
            ) => return Ok(AuthProbeResult::Unavailable),
            Err(error) => return Err(error),
        };
        let status = self
            .cli
            .probe_auth_status(&home.config_dir, &credentials)
            .await?;
        status.check_config_directory(&home.config_dir)?;
        let expected = profile
            .principal_slot_id
            .and_then(|slot| self.expected.get(&slot));
        map_auth_status(&status, expected, profile.principal_slot_id, self.now_ms())
    }
}

impl<C, V> HarnessAccountAdapter for ClaudeAccountAdapter<C, V>
where
    C: ClaudeCliPort,
    V: AccountCredentialCustodyPort + Send + Sync,
{
    type LaunchSpec = ClaudeLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Claude
    }
    /// Many profiles per provider, each with its own quota windows and sticky pins.
    fn policy(&self) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            supports_quota_telemetry: true,
            supports_device_code_onboarding: false,
            supports_extension_projection: false,
        }
    }
    fn onboarding_methods(
        &self,
    ) -> impl Future<Output = Result<Vec<OnboardingMethod>, AdapterPortError>> + Send {
        std::future::ready(Ok(vec![
            OnboardingMethod::SetupToken,
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::CloudVaultLease,
        ]))
    }
    async fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        _ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        check_profile(profile)?;
        match (&profile.credential, method) {
            (CredentialClass::Personal { .. }, OnboardingMethod::SetupToken) => {
                let home = self.prepare_door(profile).await?;
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "CLAUDE_CONFIG_DIR={} claude setup-token",
                        shell_quote(&home.config_dir.to_string_lossy())
                    ),
                })
            }
            (CredentialClass::Personal { .. }, OnboardingMethod::BrowserCodePaste) => {
                let home = self.prepare_door(profile).await?;
                let config_dir = shell_quote(&home.config_dir.to_string_lossy());
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "CLAUDE_CONFIG_DIR={config_dir} claude auth login --claudeai \
                         (Claude subscription; for an Anthropic Console account run \
                         CLAUDE_CONFIG_DIR={config_dir} claude auth login --console)"
                    ),
                })
            }
            (CredentialClass::OrgCommercial { .. }, OnboardingMethod::CloudVaultLease) => {
                Ok(OnboardingChallenge::CloudVaultBind {
                    vault_account_id: String::from(profile.profile_id),
                })
            }
            (
                CredentialClass::Personal { .. },
                OnboardingMethod::CloudVaultLease
                | OnboardingMethod::DeviceCode
                | OnboardingMethod::NativeApiKey,
            )
            | (
                CredentialClass::OrgCommercial { .. },
                OnboardingMethod::SetupToken
                | OnboardingMethod::BrowserCodePaste
                | OnboardingMethod::DeviceCode
                | OnboardingMethod::NativeApiKey,
            ) => Err(AdapterPortError::NotSupported),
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
        check_profile(profile)?;
        let (home, credentials) = self.probe_context(profile).await?;
        Ok(self.cli.probe_quota(&home.config_dir, &credentials).await?)
    }
    /// A personal profile needs its requester: use `launch_spec_for_requester`.
    async fn launch_spec(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        check_profile(profile)?;
        match profile.credential {
            CredentialClass::Personal { .. } => Err(AdapterPortError::NotSupported),
            CredentialClass::OrgCommercial { .. } => Ok(self.build(profile, epoch, mode).await?),
        }
    }
    async fn project_extensions(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, AdapterPortError> {
        check_profile(profile)?;
        let home = self.homes.home_paths(profile)?;
        Ok(self
            .cli
            .project_extensions(&home.config_dir, revision, digest)
            .await?)
    }
}

#[cfg(test)]
#[path = "adapter_test.rs"]
mod tests;
