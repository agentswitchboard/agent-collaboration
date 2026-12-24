use crate::{
    CodexAdapterError as Error, CodexHomeManager, CodexLaunchSpec, CodexTransportConnector,
    ProfileHomeSpec, build_launch_spec, transport::request_typed, wire,
};
use router_clock::RuntimeClock;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AdapterPortError,
    AuthProbeResult, CeremonyId, CommercialLeaseOutcome, CredentialClass, DoorEpoch,
    HarnessAccountAdapter, HeldVaultCustodyPort, LaunchMode, LocalPrincipalDigest,
    OnboardingChallenge, OnboardingMethod, PersonId, PrincipalSlotId, ProfileHomeKind,
    ProfileQuotaHealth, ProjectionReport, ProviderPolicyDescriptor,
};
use vendor_protocol::codex::{
    ChatgptDeviceCodeLoginAccountParams, LoginAccountParams, LogoutAccountParams,
};

pub struct CodexAccountAdapter<C> {
    vault: Arc<dyn AccountCredentialCustodyPort>,
    homes: CodexHomeManager,
    connector: C,
    clock: Arc<dyn RuntimeClock>,
    executable: PathBuf,
    remote_control: bool,
    device_code_lifetime: Duration,
    expected: BTreeMap<PrincipalSlotId, LocalPrincipalDigest>,
}

impl<C: CodexTransportConnector> CodexAccountAdapter<C> {
    pub fn new(
        homes: CodexHomeManager,
        connector: C,
        clock: Arc<dyn RuntimeClock>,
        executable: PathBuf,
        remote_control: bool,
        device_code_lifetime: Duration,
    ) -> Self {
        Self {
            vault: Arc::new(HeldVaultCustodyPort),
            homes,
            connector,
            clock,
            executable,
            remote_control,
            device_code_lifetime,
            expected: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn with_custody(mut self, vault: Arc<dyn AccountCredentialCustodyPort>) -> Self {
        self.vault = vault;
        self
    }

    pub async fn launch_spec_for_requester(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<CodexLaunchSpec, Error> {
        if let CredentialClass::Personal { owner_person_id } = &profile.credential
            && owner_person_id != requester
        {
            return Err(Error::PersonalCrossPersonForbidden);
        }
        self.authorized_launch(profile, epoch, mode).await
    }

    async fn authorized_launch(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<CodexLaunchSpec, Error> {
        if profile.home != ProfileHomeKind::ManagedIsolated {
            return Err(Error::DefaultHomeProtected);
        }
        let home = self.prepare(profile).await?;
        let mut spec = build_launch_spec(&self.executable, &home, epoch, mode, self.remote_control);
        spec.bind_skill_roots(self.homes.launch_roots(&home)?);
        if matches!(profile.credential, CredentialClass::OrgCommercial { .. }) {
            match self
                .vault
                .acquire_commercial_lease(profile)
                .await
                .map_err(|_| Error::HeldVaultSeamUnavailable)?
            {
                CommercialLeaseOutcome::Active {
                    lease_id,
                    delivery,
                    expires_at_ms,
                } => {
                    spec.apply_lease(
                        lease_id,
                        delivery,
                        expires_at_ms,
                        self.clock.utc_now().timestamp_millis(),
                    )?;
                }
                CommercialLeaseOutcome::HeldVaultSeamUnavailable => {
                    return Err(Error::HeldVaultSeamUnavailable);
                }
                CommercialLeaseOutcome::AwaitingApproval { .. }
                | CommercialLeaseOutcome::Refused { .. }
                | CommercialLeaseOutcome::Renewing { .. } => {
                    return Err(Error::CommercialLeaseInactive);
                }
            }
        }
        Ok(spec)
    }

    pub fn set_expected_principal(&mut self, slot: PrincipalSlotId, digest: LocalPrincipalDigest) {
        self.expected.insert(slot, digest);
    }

    async fn prepare(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        let homes = self.homes.clone();
        let profile = profile.clone();
        tokio::task::spawn_blocking(move || homes.prepare_profile_home(&profile))
            .await
            .map_err(|_| Error::TransportUnavailable)?
    }

    async fn mutation_transport(
        &self,
        profile: &AccountProfile,
        confirm_default_home: bool,
    ) -> Result<C::Transport, Error> {
        let spec = self.prepare(profile).await?;
        if spec.kind == ProfileHomeKind::DefaultHome {
            let homes = self.homes.clone();
            tokio::task::spawn_blocking(move || {
                homes.authorize_default_home_mutation(confirm_default_home)
            })
            .await
            .map_err(|_| Error::TransportUnavailable)??;
        }
        self.connector.connect(&spec).await
    }

    pub async fn begin_device_login(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
        confirm_default_home: bool,
    ) -> Result<OnboardingChallenge, Error> {
        let mut transport = self
            .mutation_transport(profile, confirm_default_home)
            .await?;
        Ok(self
            .start_connected_device_login(&mut transport, ceremony)
            .await?
            .1)
    }

    /// The caller keeps this connection open for the matching completion notification.
    pub async fn start_connected_device_login(
        &self,
        transport: &mut C::Transport,
        ceremony: CeremonyId,
    ) -> Result<(String, OnboardingChallenge), Error> {
        let params =
            LoginAccountParams::ChatgptDeviceCode(Box::new(ChatgptDeviceCodeLoginAccountParams {}));
        wire::validate_login_start_params(&params)?;
        let ttl = i64::try_from(self.device_code_lifetime.as_millis())
            .ok()
            .filter(|ttl| *ttl > 0)
            .ok_or_else(|| wire::invalid("invalid challenge lifetime"))?;
        let expires_at_ms = self
            .clock
            .utc_now()
            .timestamp_millis()
            .checked_add(ttl)
            .ok_or_else(|| wire::invalid("challenge expiry overflow"))?;
        let response = request_typed(transport, params).await?;
        let vendor_protocol::codex::LoginAccountResponse::ChatgptDeviceCode(code) = &response
        else {
            return Err(wire::invalid("unexpected login response"));
        };
        let login_id = code.login_id.clone();
        Ok((
            login_id,
            wire::map_device_code_login_response(response, expires_at_ms, ceremony)?,
        ))
    }

    pub async fn logout(
        &self,
        profile: &AccountProfile,
        confirm_default_home: bool,
    ) -> Result<(), Error> {
        let mut transport = self
            .mutation_transport(profile, confirm_default_home)
            .await?;
        request_typed(&mut transport, LogoutAccountParams).await?;
        Ok(())
    }
}

impl<C: CodexTransportConnector> HarnessAccountAdapter for CodexAccountAdapter<C> {
    type LaunchSpec = CodexLaunchSpec;
    fn harness_kind(&self) -> AccountHarnessKind {
        AccountHarnessKind::Codex
    }
    fn policy(&self) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            supports_quota_telemetry: true,
            supports_device_code_onboarding: true,
            supports_extension_projection: false,
        }
    }
    fn onboarding_methods(
        &self,
    ) -> impl Future<Output = Result<Vec<OnboardingMethod>, AdapterPortError>> + Send {
        std::future::ready(Ok(vec![OnboardingMethod::DeviceCode]))
    }
    async fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        if method != OnboardingMethod::DeviceCode {
            return Err(AdapterPortError::NotSupported);
        }
        self.begin_device_login(profile, ceremony, false)
            .await
            .map_err(Into::into)
    }
    async fn probe_auth(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, AdapterPortError> {
        let mut transport = self
            .connector
            .connect(&self.prepare(profile).await?)
            .await?;
        let response =
            request_typed(&mut transport, wire::encode_account_read_params(false)).await?;
        if response.account.as_ref().and_then(Option::as_ref).is_none() {
            return Ok(AuthProbeResult::SignedOut);
        }
        let slot = profile
            .principal_slot_id
            .ok_or(AdapterPortError::Unavailable)?;
        wire::map_account_read(response, self.expected.get(&slot), slot).map_err(Into::into)
    }
    async fn probe_quota(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        let mut transport = self
            .connector
            .connect(&self.prepare(profile).await?)
            .await?;
        let response =
            request_typed(&mut transport, wire::encode_rate_limits_read_params()).await?;
        wire::map_rate_limits_read(response, self.clock.utc_now().timestamp_millis())
            .map_err(Into::into)
    }
    async fn launch_spec(
        &self,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        match profile.credential {
            CredentialClass::Personal { .. } => Err(AdapterPortError::NotSupported),
            CredentialClass::OrgCommercial { .. } => {
                Ok(self.authorized_launch(profile, epoch, mode).await?)
            }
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

impl<C> CodexAccountAdapter<C> {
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
