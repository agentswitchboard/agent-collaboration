use crate::{
    AntigravityAdapterError as Error, AntigravityCliPort, AntigravityClock,
    AntigravityCredentialSource, AntigravityHomeManager, AntigravityLaunchSpec,
    AntigravityProfileHome, CommercialDeliveryKind, api_key,
    launch_spec::{
        AGY_FORCE_FILE_TOKEN_STORAGE_ENV, GATEWAY_BASE_URL_ENV, GEMINI_API_KEY_ENV, HOME_ENV,
        build_launch_spec,
    },
    map_agy_auth_status,
};
use std::{
    convert::Infallible,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AdapterPortError,
    AuthProbeResult, CeremonyId, CommercialCredentialDelivery, CommercialLeaseOutcome,
    CredentialClass, DoorEpoch, HarnessAccountAdapter, LaunchMode, OnboardingChallenge,
    OnboardingMethod, PersonId, ProfileHomeKind, ProfileQuotaHealth, ProjectionReport,
    ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{CustodyStoreId, HarnessToken, SecretCustodyBackend};
use zeroize::Zeroizing;

type Credentials = Vec<(String, Zeroizing<String>)>;

const PERSONAL_KEY_MODE: &str = "gemini-api-key";
const COMMERCIAL_LEASE_MODE: &str = "commercial-lease";

/// Antigravity accounts: isolated homes, the official `agy login` inside them, personal
/// Gemini API keys in local custody and commercial credentials only through the vault seam.
pub struct AntigravityAccountAdapter<C, V> {
    homes: AntigravityHomeManager,
    cli: C,
    custody: Arc<dyn SecretCustodyBackend>,
    custody_store: CustodyStoreId,
    vault: V,
    clock: Arc<dyn AntigravityClock>,
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn check_profile(profile: &AccountProfile) -> Result<(), Error> {
    if profile.harness != AccountHarnessKind::Antigravity {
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
                    GATEWAY_BASE_URL_ENV.to_owned(),
                    Zeroizing::new(endpoint_url),
                ),
                (GEMINI_API_KEY_ENV.to_owned(), bearer_token),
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

/// The credential mode a probe reports when `agy` itself is not signed in.
fn credential_mode(source: &AntigravityCredentialSource) -> Option<&'static str> {
    match source {
        AntigravityCredentialSource::PersonalOAuthLogin => None,
        AntigravityCredentialSource::PersonalApiKey => Some(PERSONAL_KEY_MODE),
        AntigravityCredentialSource::CommercialLease { .. } => Some(COMMERCIAL_LEASE_MODE),
    }
}

impl<V> AntigravityAccountAdapter<crate::NativeAntigravityCli, V> {
    /// The startup worker and all subsequent probes must use the same executable.
    pub fn bind_provider_executable(&self, path: PathBuf) -> Result<(), Error> {
        self.cli.bind_executable(path)
    }
}

impl<C, V> AntigravityAccountAdapter<C, V>
where
    C: AntigravityCliPort,
    V: AccountCredentialCustodyPort + Send + Sync,
{
    pub fn new(
        homes: AntigravityHomeManager,
        cli: C,
        custody: Arc<dyn SecretCustodyBackend>,
        custody_store: CustodyStoreId,
        vault: V,
        clock: Arc<dyn AntigravityClock>,
    ) -> Self {
        Self {
            homes,
            cli,
            custody,
            custody_store,
            vault,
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
        vault: V,
        clock: Arc<dyn AntigravityClock>,
    ) -> Result<Self, Error> {
        let homes = AntigravityHomeManager::for_router_root(router_root, default_gemini_dir)?;
        Ok(Self::new(homes, cli, custody, custody_store, vault, clock))
    }

    pub fn homes(&self) -> &AntigravityHomeManager {
        &self.homes
    }

    /// Raw Google OAuth tokens never leave the official CLI's isolated home: no request,
    /// for any profile, reads or exports them for an HTTP proxy. The `Ok` type is
    /// uninhabited, so no caller can ever receive a token from this door.
    pub fn extract_oauth_tokens_for_proxy(
        &self,
        _profile: &AccountProfile,
    ) -> Result<Infallible, Error> {
        Err(Error::OAuthTokenExtractionForbidden)
    }

    /// Prepare the isolated home and outbound rule without disturbing a running worker.
    pub async fn prepare_door(
        &self,
        profile: &AccountProfile,
    ) -> Result<AntigravityProfileHome, Error> {
        check_profile(profile)?;
        let homes = self.homes.clone();
        let profile = profile.clone();
        tokio::task::spawn_blocking(move || {
            let home = homes.prepare_profile_home(&profile)?;
            homes.ensure_profile_acp_settings(&profile)?;
            Ok(home)
        })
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

    /// Seal a personal Gemini API key. Commercial credentials never enter local custody.
    pub async fn seal_gemini_api_key(
        &self,
        profile: &AccountProfile,
        key: &HarnessToken,
    ) -> Result<(), Error> {
        check_profile(profile)?;
        if !matches!(profile.credential, CredentialClass::Personal { .. }) {
            return Err(Error::CredentialClassMismatch);
        }
        let id = profile.profile_id;
        let key = HarnessToken::copy_from(key.expose_secret()).ok_or(Error::Custody(
            switchboard_credential_custody::CustodyError::InvalidSecret,
        ))?;
        self.custody(move |custody, store| api_key::seal(custody, store, id, &key))
            .await
    }

    pub async fn delete_gemini_api_key(&self, profile: &AccountProfile) -> Result<bool, Error> {
        check_profile(profile)?;
        let id = profile.profile_id;
        self.custody(move |custody, _| api_key::delete(custody, id))
            .await
    }

    async fn personal_credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<(AntigravityCredentialSource, Credentials), Error> {
        let id = profile.profile_id;
        let key = self
            .custody(move |custody, store| api_key::load(custody, store, id))
            .await?;
        Ok(match key {
            Some(key) => (
                AntigravityCredentialSource::PersonalApiKey,
                vec![(
                    GEMINI_API_KEY_ENV.to_owned(),
                    Zeroizing::new(key.expose_secret().to_owned()),
                )],
            ),
            None => (AntigravityCredentialSource::PersonalOAuthLogin, Vec::new()),
        })
    }

    /// Only an unexpired active lease yields credentials. No ambient fallback exists.
    async fn commercial_credentials(
        &self,
        profile: &AccountProfile,
    ) -> Result<(AntigravityCredentialSource, Credentials), Error> {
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
                if self.clock.now_ms() >= expires_at_ms {
                    return Err(Error::CommercialLeaseExpired);
                }
                switchboard_account_contracts::validate_commercial_lease_delivery(&delivery)
                    .map_err(|_| Error::InvalidLeaseVariable)?;
                let (kind, credentials) = delivery_credentials(delivery);
                crate::launch_spec::validate_credentials(&credentials)?;
                Ok((
                    AntigravityCredentialSource::CommercialLease {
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
    ) -> Result<(AntigravityCredentialSource, Credentials), Error> {
        match &profile.credential {
            CredentialClass::Personal { .. } => self.personal_credentials(profile).await,
            CredentialClass::OrgCommercial { .. } => self.commercial_credentials(profile).await,
        }
    }

    /// The launch entry for a person, on both `Create` and `RestorePinned`. A personal
    /// profile serves only its owner.
    pub async fn launch_spec_for_requester(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<AntigravityLaunchSpec, Error> {
        check_profile(profile)?;
        match &profile.credential {
            CredentialClass::Personal { owner_person_id } if owner_person_id != requester => {
                return Err(Error::PersonalCrossPersonForbidden);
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
    ) -> Result<AntigravityLaunchSpec, Error> {
        let home = self.prepare_door(profile).await?;
        let (source, credentials) = self.credentials(profile).await?;
        let relative = self.homes.app_data_dir_relative(&home)?;
        build_launch_spec(
            &home,
            self.homes.host_gemini_dir(),
            relative,
            epoch,
            mode,
            source,
            credentials,
        )
    }

    async fn probe_context(
        &self,
        profile: &AccountProfile,
    ) -> Result<
        (
            AntigravityProfileHome,
            AntigravityCredentialSource,
            Credentials,
        ),
        Error,
    > {
        let home = self.prepare_door(profile).await?;
        let (source, credentials) = self.credentials(profile).await?;
        Ok((home, source, credentials))
    }

    pub async fn probe_auth_status(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, Error> {
        check_profile(profile)?;
        let (home, source, credentials) = match self.probe_context(profile).await {
            Ok(context) => context,
            Err(
                Error::VaultSeamUnavailable
                | Error::CommercialLeasePending
                | Error::CommercialLeaseRefused
                | Error::CommercialLeaseExpired,
            ) => return Ok(AuthProbeResult::Unavailable),
            Err(error) => return Err(error),
        };
        let signed_in_as = self.cli.probe_auth_status(&home.home, &credentials).await?;
        let expected = if let (Some(id), Some(_)) = (&signed_in_as, profile.principal_slot_id) {
            let homes = self.homes.clone();
            let profile_id = profile.profile_id;
            let principal = crate::auth_status::oauth_principal(id);
            Some(
                self.custody(move |backend, store| {
                    crate::principal_binding::bind_or_load(
                        &homes, backend, store, profile_id, &principal,
                    )
                })
                .await?,
            )
        } else {
            None
        };
        map_agy_auth_status(
            signed_in_as.as_deref(),
            credential_mode(&source),
            profile.profile_id,
            expected.as_ref(),
            profile.principal_slot_id,
        )
    }
}

impl<C, V> HarnessAccountAdapter for AntigravityAccountAdapter<C, V>
where
    C: AntigravityCliPort,
    V: AccountCredentialCustodyPort + Send + Sync,
{
    type LaunchSpec = AntigravityLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Antigravity
    }
    /// Many profiles per provider, each with its own `agy usage` windows and sticky pins.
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
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey,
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
            (CredentialClass::Personal { .. }, OnboardingMethod::BrowserCodePaste) => {
                let home = self.prepare_door(profile).await?;
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "{HOME_ENV}={} {AGY_FORCE_FILE_TOKEN_STORAGE_ENV}=1 agy login --no-browser",
                        shell_quote(&home.home.to_string_lossy())
                    ),
                })
            }
            (CredentialClass::Personal { .. }, OnboardingMethod::NativeApiKey) => {
                self.prepare_door(profile).await?;
                Ok(OnboardingChallenge::LocalCliInstruction {
                    command_hint: format!(
                        "seal a Gemini API key for profile {} in Router custody; it is \
                         delivered only as {GEMINI_API_KEY_ENV} to this profile's agy",
                        String::from(profile.profile_id)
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
                | OnboardingMethod::SetupToken,
            )
            | (
                CredentialClass::OrgCommercial { .. },
                OnboardingMethod::BrowserCodePaste
                | OnboardingMethod::NativeApiKey
                | OnboardingMethod::DeviceCode
                | OnboardingMethod::SetupToken,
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
        let (home, _, credentials) = self.probe_context(profile).await?;
        let observed_at_ms = self.clock.now_ms();
        Ok(self
            .cli
            .probe_quota(&home.home, &credentials, observed_at_ms)
            .await?)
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
        let homes = self.homes.clone();
        let profile = profile.clone();
        let digest = digest.to_owned();
        tokio::task::spawn_blocking(move || {
            homes.inspect_workspace_skill_projection(&profile, revision, &digest)
        })
        .await
        .map_err(|_| AdapterPortError::Unavailable)?
    }
}

impl<C, V> AntigravityAccountAdapter<C, V> {
    pub fn apply_workspace_skill_bundle(
        &self,
        profile: &AccountProfile,
        bundle: &switchboard_account_contracts::WorkspaceSkillBundle,
    ) -> Result<ProjectionReport, AdapterPortError> {
        self.homes.apply_workspace_skill_bundle(profile, bundle)
    }

    pub fn inspect_workspace_skill_projection(
        &self,
        profile: &AccountProfile,
        revision: u64,
        digest: &str,
    ) -> Result<ProjectionReport, AdapterPortError> {
        self.homes
            .inspect_workspace_skill_projection(profile, revision, digest)
    }
}

#[cfg(test)]
#[path = "adapter_test.rs"]
pub(crate) mod tests;
