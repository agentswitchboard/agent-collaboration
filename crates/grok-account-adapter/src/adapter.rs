use crate::{
    GrokAdapterError as Error, GrokCliPort, GrokLaunchSpec, GrokProfileHomeManager,
    SystemGrokCliPort, auth_status,
};
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AdapterPortError,
    AuthProbeResult, CeremonyId, CredentialClass, DoorEpoch, HarnessAccountAdapter, LaunchMode,
    OnboardingChallenge, OnboardingMethod, PersonId, ProfileQuotaHealth, ProjectionReport,
    ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{
    HarnessToken, HarnessTokenContext, HarnessTokenSealer, HeldVaultCustodyPort,
    SecretCustodyBackend,
};

pub struct GrokAccountAdapter<C = SystemGrokCliPort, V = HeldVaultCustodyPort> {
    pub(crate) homes: GrokProfileHomeManager,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    executable: PathBuf,
    cli: C,
    vault: V,
    backend: Arc<dyn SecretCustodyBackend>,
    sealer: Arc<HarnessTokenSealer>,
    requester: Option<PersonId>,
}
impl<C: GrokCliPort, V: AccountCredentialCustodyPort + Send + Sync> GrokAccountAdapter<C, V> {
    pub fn new(
        homes: GrokProfileHomeManager,
        clock: Arc<dyn RuntimeClock>,
        executable: PathBuf,
        cli: C,
        vault: V,
        backend: Arc<dyn SecretCustodyBackend>,
        sealer: Arc<HarnessTokenSealer>,
    ) -> Self {
        Self {
            homes,
            clock,
            executable,
            cli,
            vault,
            backend,
            sealer,
            requester: None,
        }
    }
    #[must_use]
    pub fn with_requester(mut self, person: PersonId) -> Self {
        self.requester = Some(person);
        self
    }
    pub fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
    fn personal_context(&self, p: &AccountProfile) -> Result<HarnessTokenContext, Error> {
        if !matches!(&p.credential,CredentialClass::Personal{owner_person_id} if self.requester.as_ref()==Some(owner_person_id))
            || p.harness != self.harness_kind()
            || p.home != switchboard_account_contracts::ProfileHomeKind::ManagedIsolated
        {
            return Err(Error::OutsideScope);
        }
        HarnessTokenContext::new(p.profile_id, "grok", "personal-api-key", 1)
            .map_err(|_| Error::Unavailable)
    }
    pub fn store_personal_api_key(
        &self,
        p: &AccountProfile,
        key: &HarnessToken,
    ) -> Result<(), Error> {
        self.sealer
            .store_sealed_token(self.backend.as_ref(), &self.personal_context(p)?, key)
            .map_err(|_| Error::Unavailable)
    }
    pub fn extract_oauth_token(&self, _profile: &AccountProfile) -> Result<HarnessToken, Error> {
        Err(Error::OAuthExtractionRefused)
    }

    pub async fn launch_for(
        &self,
        p: &AccountProfile,
        requester: Option<&PersonId>,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<GrokLaunchSpec, Error> {
        let home = self.homes.prepare_profile_home(p)?;
        self.launch_in_home(home, p, requester, epoch, mode).await
    }
    pub(crate) async fn launch_in_home(
        &self,
        home: crate::GrokProfileHome,
        p: &AccountProfile,
        requester: Option<&PersonId>,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<GrokLaunchSpec, Error> {
        let mut spec = GrokLaunchSpec::prepare(
            home,
            p,
            requester,
            epoch,
            mode,
            &self.vault,
            self.clock.as_ref(),
        )
        .await?;
        if matches!(p.credential, CredentialClass::Personal { .. }) {
            let context = HarnessTokenContext::new(p.profile_id, "grok", "personal-api-key", 1)
                .map_err(|_| Error::Unavailable)?;
            let backend = self.backend.clone();
            let sealer = self.sealer.clone();
            let token = tokio::task::spawn_blocking(move || {
                sealer.load_sealed_token(backend.as_ref(), &context)
            })
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)?;
            if let Some(token) = token {
                spec.environment.set_personal_key(token.expose_secret())?;
            }
        }
        Ok(spec)
    }
}
impl<C: GrokCliPort, V: AccountCredentialCustodyPort + Send + Sync> HarnessAccountAdapter
    for GrokAccountAdapter<C, V>
{
    type LaunchSpec = GrokLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::GrokBuild
    }
    fn policy(&self) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            supports_quota_telemetry: false,
            supports_device_code_onboarding: true,
            supports_extension_projection: false,
        }
    }
    async fn onboarding_methods(&self) -> Result<Vec<OnboardingMethod>, AdapterPortError> {
        Ok(vec![OnboardingMethod::DeviceCode])
    }
    async fn begin_onboarding(
        &self,
        p: &AccountProfile,
        _ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        if method != OnboardingMethod::DeviceCode {
            return Err(AdapterPortError::NotSupported);
        }
        self.personal_context(p)?;
        let (home, _lock) = self.homes.lock_home(p)?;
        router_clock::timeout(
            self.clock.as_ref(),
            Duration::from_secs(900),
            self.cli.start_device_login(&home, &self.executable),
        )
        .await
        .map_err(|_| AdapterPortError::Unavailable)??;
        Ok(OnboardingChallenge::LocalCliInstruction {
            command_hint: "Check the isolated Grok login status".into(),
        })
    }
    async fn probe_auth(&self, p: &AccountProfile) -> Result<AuthProbeResult, AdapterPortError> {
        let home = self.homes.prepare_profile_home(p)?;
        let result = router_clock::timeout(
            self.clock.as_ref(),
            Duration::from_secs(10),
            self.cli.probe_auth_status(&home, &self.executable),
        )
        .await;
        let Ok(Ok(bytes)) = result else {
            return Ok(AuthProbeResult::Unavailable);
        };
        let Some(slot) = p.principal_slot_id else {
            return Ok(AuthProbeResult::Unavailable);
        };
        let sealer = self.sealer.clone();
        let now_ms = self.now_ms();
        let router_root = self.homes.router_root().to_owned();
        let status = tokio::task::spawn_blocking(move || {
            auth_status::parse_with_principal(&bytes, |subject, observed| {
                match sealer.bind_or_check_principal(
                    &router_root,
                    home.profile_id(),
                    "grok",
                    subject,
                    now_ms,
                ) {
                    Ok(None) => auth_status::authenticated(slot, observed),
                    Ok(Some(expected)) => AuthProbeResult::PrincipalMismatch { expected, observed },
                    Err(_) => AuthProbeResult::Unavailable,
                }
            })
        })
        .await
        .map_err(|_| AdapterPortError::Unavailable)?;
        Ok(status)
    }
    async fn probe_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        let home = self.homes.prepare_profile_home(p)?;
        let result = router_clock::timeout(
            self.clock.as_ref(),
            Duration::from_secs(10),
            self.cli.probe_usage_json(&home, &self.executable),
        )
        .await
        .map_err(|_| AdapterPortError::Unavailable)?;
        match result {
            Err(Error::HeadlessUsageRefused) => Err(AdapterPortError::NotSupported),
            Ok(bytes) if crate::cli_port::headless_usage_refusal(&bytes) => {
                Err(AdapterPortError::NotSupported)
            }
            Ok(bytes) => Ok(crate::parse_grok_usage_json(&bytes, self.now_ms())?),
            Err(_) => Err(AdapterPortError::Unavailable),
        }
    }
    async fn launch_spec(
        &self,
        p: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        Ok(self
            .launch_for(p, self.requester.as_ref(), epoch, mode)
            .await?)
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

impl<C, V> GrokAccountAdapter<C, V> {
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
