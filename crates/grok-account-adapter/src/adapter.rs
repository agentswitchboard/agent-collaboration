use crate::{
    GrokAdapterError as Error, GrokCliPort, GrokLaunchSpec, GrokProfileHomeManager,
    SystemGrokCliPort, auth_status,
};
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError, AuthProbeResult, CeremonyId, DoorEpoch,
    HarnessAccountAdapter, HarnessAuthMethod, LaunchMode, OnboardingChallenge, OnboardingMethod,
    PersonId, ProfileQuotaHealth, ProjectionReport, ProviderPolicyDescriptor,
};
use switchboard_credential_custody::{
    HarnessToken, HarnessTokenContext, HarnessTokenSealer, SecretCustodyBackend,
};

pub struct GrokAccountAdapter<C = SystemGrokCliPort> {
    pub(crate) homes: GrokProfileHomeManager,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    executable: PathBuf,
    cli: C,
    backend: Arc<dyn SecretCustodyBackend>,
    sealer: Arc<HarnessTokenSealer>,
    onboarding_requester: Option<PersonId>,
}
impl<C: GrokCliPort> GrokAccountAdapter<C> {
    pub fn new(
        homes: GrokProfileHomeManager,
        clock: Arc<dyn RuntimeClock>,
        executable: PathBuf,
        cli: C,
        backend: Arc<dyn SecretCustodyBackend>,
        sealer: Arc<HarnessTokenSealer>,
    ) -> Self {
        Self {
            homes,
            clock,
            executable,
            cli,
            backend,
            sealer,
            onboarding_requester: None,
        }
    }
    #[must_use]
    pub fn with_requester(mut self, person: PersonId) -> Self {
        self.onboarding_requester = Some(person);
        self
    }
    pub fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
    fn api_key_context(
        &self,
        p: &AccountProfile,
        requester: &PersonId,
    ) -> Result<HarnessTokenContext, Error> {
        if requester != &p.owner_person_id
            || p.harness != self.harness_kind()
            || p.auth_method != HarnessAuthMethod::ApiKey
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
        let requester = self
            .onboarding_requester
            .as_ref()
            .ok_or(Error::OutsideScope)?;
        let context = self.api_key_context(p, requester)?;
        self.sealer
            .store_sealed_token(self.backend.as_ref(), &context, key)
            .map_err(|_| Error::Unavailable)
    }
    pub fn extract_oauth_token(&self, _profile: &AccountProfile) -> Result<HarnessToken, Error> {
        Err(Error::OAuthExtractionRefused)
    }

    pub(crate) fn prepare_launch_home(
        &self,
        p: &AccountProfile,
        requester: &PersonId,
    ) -> Result<crate::GrokProfileHome, Error> {
        if requester != &p.owner_person_id || p.auth_method == HarnessAuthMethod::SetupToken {
            return Err(Error::OutsideScope);
        }
        self.homes.prepare_profile_home(p)
    }

    pub(crate) async fn launch_in_home(
        &self,
        home: crate::GrokProfileHome,
        p: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<GrokLaunchSpec, Error> {
        let mut spec = GrokLaunchSpec::prepare(home, epoch, mode)?;
        if p.auth_method == HarnessAuthMethod::ApiKey {
            let context = self.api_key_context(p, requester)?;
            let backend = self.backend.clone();
            let sealer = self.sealer.clone();
            let token = tokio::task::spawn_blocking(move || {
                sealer.load_sealed_token(backend.as_ref(), &context)
            })
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::Unavailable)?;
            spec.environment.set_personal_key(token.expose_secret())?;
        }
        Ok(spec)
    }
}
impl<C: GrokCliPort> HarnessAccountAdapter for GrokAccountAdapter<C> {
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
        if self.onboarding_requester.as_ref() != Some(&p.owner_person_id)
            || p.harness != self.harness_kind()
            || p.auth_method != HarnessAuthMethod::OAuth
        {
            return Err(Error::OutsideScope.into());
        }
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
        let status = auth_status::parse_grok_status(&bytes, slot);
        Ok(match (&p.local_principal_digest, status) {
            (Some(expected), AuthProbeResult::Authenticated { local_digest, .. })
                if expected != &local_digest =>
            {
                AuthProbeResult::PrincipalMismatch {
                    expected: expected.clone(),
                    observed: local_digest,
                }
            }
            (_, status) => status,
        })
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
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        let home = self.prepare_launch_home(p, requester)?;
        Ok(self.launch_in_home(home, p, requester, epoch, mode).await?)
    }
}

impl<C> GrokAccountAdapter<C> {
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
