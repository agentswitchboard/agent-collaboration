use crate::{
    CursorAdapterError as Error, CursorCliPort, CursorLaunchSpec, CursorProfileHomeManager,
    SystemCursorCliPort, auth_status,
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

pub struct CursorAccountAdapter<C = SystemCursorCliPort> {
    pub(crate) homes: CursorProfileHomeManager,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    executable: PathBuf,
    cli: C,
    backend: Arc<dyn SecretCustodyBackend>,
    sealer: Arc<HarnessTokenSealer>,
    onboarding_requester: Option<PersonId>,
}
impl<C: CursorCliPort> CursorAccountAdapter<C> {
    pub fn new(
        homes: CursorProfileHomeManager,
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
    pub(crate) async fn probe_with_executable(
        &self,
        p: &AccountProfile,
        exe: &std::path::Path,
    ) -> Result<AuthProbeResult, AdapterPortError> {
        let home = self.homes.prepare_profile_home(p)?;
        let result = router_clock::timeout(
            self.clock.as_ref(),
            Duration::from_secs(10),
            self.cli.probe_status_json(&home, exe),
        )
        .await;
        let Ok(Ok(bytes)) = result else {
            return Ok(AuthProbeResult::Unavailable);
        };
        let Some(slot) = p.principal_slot_id else {
            return Ok(AuthProbeResult::Unavailable);
        };
        let status = auth_status::parse_cursor_status(&bytes, slot);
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
        HarnessTokenContext::new(p.profile_id, "cursor", "personal-api-key", 1)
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
    ) -> Result<crate::CursorProfileHome, Error> {
        if requester != &p.owner_person_id || p.auth_method == HarnessAuthMethod::SetupToken {
            return Err(Error::OutsideScope);
        }
        self.homes.prepare_profile_home(p)
    }

    pub(crate) async fn launch_in_home(
        &self,
        home: crate::CursorProfileHome,
        p: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<CursorLaunchSpec, Error> {
        let mut spec = CursorLaunchSpec::prepare(home, epoch, mode)?;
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
impl<C: CursorCliPort> HarnessAccountAdapter for CursorAccountAdapter<C> {
    type LaunchSpec = CursorLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Cursor
    }
    fn policy(&self) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            supports_quota_telemetry: false,
            supports_device_code_onboarding: false,
            supports_extension_projection: false,
        }
    }
    async fn onboarding_methods(&self) -> Result<Vec<OnboardingMethod>, AdapterPortError> {
        Ok(vec![OnboardingMethod::BrowserCodePaste])
    }
    async fn begin_onboarding(
        &self,
        p: &AccountProfile,
        _ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        if method != OnboardingMethod::BrowserCodePaste {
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
            self.cli.start_login(&home, &self.executable),
        )
        .await
        .map_err(|_| AdapterPortError::Unavailable)??;
        Ok(OnboardingChallenge::LocalCliInstruction {
            command_hint: "Check the isolated Cursor login status".into(),
        })
    }
    async fn probe_auth(&self, p: &AccountProfile) -> Result<AuthProbeResult, AdapterPortError> {
        self.probe_with_executable(p, &self.executable).await
    }
    async fn probe_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        if p.harness != self.harness_kind() {
            return Err(AdapterPortError::Unavailable);
        }
        Err(AdapterPortError::NotSupported)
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

impl<C> CursorAccountAdapter<C> {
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
