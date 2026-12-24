use crate::auth_file_watcher::verify_api_key_file;
use crate::{
    CodexAdapterError as Error, CodexHomeManager, CodexLaunchSpec, CodexTransportConnector,
    ProfileHomeSpec, build_launch_spec, transport::request_typed, wire,
};
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError, AuthProbeResult, CeremonyId, DoorEpoch,
    HarnessAccountAdapter, HarnessAuthMethod, LaunchMode, LocalPrincipalDigest,
    OnboardingChallenge, OnboardingMethod, PersonId, ProfileQuotaHealth, ProviderPolicyDescriptor,
};
use vendor_protocol::codex::{
    Account, ApiKeyLoginAccountParams, ChatgptDeviceCodeLoginAccountParams, LoginAccountParams,
    LoginAccountResponse, LogoutAccountParams,
};
use zeroize::Zeroizing;

pub struct CodexAccountAdapter<C> {
    homes: CodexHomeManager,
    connector: C,
    clock: Arc<dyn RuntimeClock>,
    executable: PathBuf,
    remote_control: bool,
    device_code_lifetime: Duration,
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
            homes,
            connector,
            clock,
            executable,
            remote_control,
            device_code_lifetime,
        }
    }

    async fn prepare(&self, profile: &AccountProfile) -> Result<ProfileHomeSpec, Error> {
        let homes = self.homes.clone();
        let profile = profile.clone();
        tokio::task::spawn_blocking(move || homes.prepare_profile_home(&profile))
            .await
            .map_err(|_| Error::TransportUnavailable)?
    }

    /// The native app-server writes the profile's auth.json. Acknowledgement alone
    /// cannot distinguish file storage from another credential backend.
    pub async fn login_with_api_key(
        &self,
        profile: &AccountProfile,
        api_key: Zeroizing<String>,
    ) -> Result<(), Error> {
        if profile.auth_method != HarnessAuthMethod::ApiKey {
            return Err(Error::UnsupportedAuthMethod);
        }
        wire::validate_api_key(&api_key)?;
        let home = self.prepare(profile).await?;
        let mut transport = self.connector.connect(&home).await?;
        let params = LoginAccountParams::ApiKey(Box::new(ApiKeyLoginAccountParams {
            api_key: api_key.as_str().to_owned(),
        }));
        if !matches!(
            request_typed(&mut transport, params).await,
            Ok(LoginAccountResponse::ApiKey(_))
        ) {
            return Err(Error::LoginOutcomeUnknown {
                profile_id: profile.profile_id,
            });
        }
        verify_api_key_file(home.root_dir.join("auth.json"), Some(api_key)).await?;
        Ok(())
    }

    pub async fn begin_device_login(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
    ) -> Result<OnboardingChallenge, Error> {
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::UnsupportedAuthMethod);
        }
        let mut transport = self
            .connector
            .connect(&self.prepare(profile).await?)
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

    pub async fn logout(&self, profile: &AccountProfile) -> Result<(), Error> {
        let mut transport = self
            .connector
            .connect(&self.prepare(profile).await?)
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
            supports_extension_projection: true,
        }
    }
    fn onboarding_methods(
        &self,
    ) -> impl Future<Output = Result<Vec<OnboardingMethod>, AdapterPortError>> + Send {
        std::future::ready(Ok(vec![
            OnboardingMethod::DeviceCode,
            OnboardingMethod::NativeApiKey,
        ]))
    }
    async fn begin_onboarding(
        &self,
        profile: &AccountProfile,
        ceremony: CeremonyId,
        method: OnboardingMethod,
    ) -> Result<OnboardingChallenge, AdapterPortError> {
        if method == OnboardingMethod::DeviceCode {
            return self
                .begin_device_login(profile, ceremony)
                .await
                .map_err(Into::into);
        }
        if method != OnboardingMethod::NativeApiKey
            || profile.auth_method != HarnessAuthMethod::ApiKey
        {
            return Err(AdapterPortError::NotSupported);
        }
        let home = self.prepare(profile).await?;
        Ok(OnboardingChallenge::LocalCliInstruction {
            command_hint: crate::launch_spec::api_key_login_hint(&home.root_dir, &self.executable)?,
        })
    }
    async fn probe_auth(
        &self,
        profile: &AccountProfile,
    ) -> Result<AuthProbeResult, AdapterPortError> {
        let home = self.prepare(profile).await?;
        let mut transport = self.connector.connect(&home).await?;
        let response =
            request_typed(&mut transport, wire::encode_account_read_params(false)).await?;
        if response.account.as_ref().and_then(Option::as_ref).is_none() {
            return Ok(AuthProbeResult::SignedOut);
        }
        let slot = profile
            .principal_slot_id
            .ok_or(AdapterPortError::Unavailable)?;
        let expected = profile.local_principal_digest.as_ref();
        if profile.auth_method == HarnessAuthMethod::OAuth {
            return wire::map_account_read(response, expected, slot).map_err(Into::into);
        }
        if !matches!(response.account.flatten(), Some(Account::ApiKey(_))) {
            return Ok(AuthProbeResult::ReauthRequired {
                reason: "Codex API key required".into(),
            });
        }
        verify_api_key_file(home.root_dir.join("auth.json"), None).await?;
        // Codex supplies no user ID for API keys. Rotation keeps the same profile identity.
        let local_digest = LocalPrincipalDigest::try_from(format!(
            "codex-api-key:{}",
            String::from(profile.profile_id)
        ))
        .map_err(|_| AdapterPortError::Unavailable)?;
        if let Some(expected) = expected
            && expected != &local_digest
        {
            return Ok(AuthProbeResult::PrincipalMismatch {
                expected: expected.clone(),
                observed: local_digest,
            });
        }
        Ok(AuthProbeResult::Authenticated {
            local_digest,
            principal_slot_id: slot,
            auth_mode: "apiKey".into(),
            plan_type: None,
        })
    }
    async fn probe_quota(
        &self,
        profile: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        // ChatGPT quota windows are unavailable by design for native API keys.
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(AdapterPortError::NotSupported);
        }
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
        requester: &PersonId,
        epoch: DoorEpoch,
        mode: LaunchMode,
    ) -> Result<Self::LaunchSpec, AdapterPortError> {
        if &profile.owner_person_id != requester {
            return Err(Error::OwnerMismatch.into());
        }
        let home = self.prepare(profile).await?;
        let mut spec = build_launch_spec(&self.executable, &home, epoch, mode, self.remote_control);
        spec.bind_skill_roots(&home, self.homes.default_codex_home())?;
        Ok(spec)
    }
}
