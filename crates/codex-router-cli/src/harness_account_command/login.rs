#![deny(clippy::wildcard_enum_match_arm)]
use super::{Accounts, HarnessAccountCommandError as Error, profiles::entropy};
use codex_account_adapter::{CodexDeviceLogin, CodexHomeManager};
use codex_native_integration::CodexPaths;
use std::{io::Write, path::PathBuf, time::Duration};
use switchboard_account_contracts::{
    AccountProfileId, CeremonyId, HarnessAuthMethod, OnboardingChallenge,
};

const DEVICE_CODE_LIFETIME: Duration = Duration::from_secs(900);

impl Accounts {
    fn codex_executable(&self, executable: Option<PathBuf>) -> PathBuf {
        executable.unwrap_or_else(|| {
            let managed =
                CodexPaths::from_codex_home(self.default_home.clone()).managed_executable();
            if managed.is_file() {
                managed
            } else {
                "codex".into()
            }
        })
    }

    pub(super) async fn login_with_api_key(
        &self,
        id: AccountProfileId,
        executable: Option<PathBuf>,
    ) -> Result<switchboard_account_contracts::AccountProfile, Error> {
        let profile = self.profile(id).await?;
        if profile.auth_method != HarnessAuthMethod::ApiKey {
            return Err(Error::ApiKeyRequired);
        }
        let key = super::credential::read_credential().await?;
        let homes = CodexHomeManager::for_router_root(
            &std::path::absolute(&self.root)?,
            self.default_home.clone(),
        )?;
        let executable = self.codex_executable(executable);
        homes
            .login_with_api_key(
                &profile,
                &executable,
                key.expose_secret(),
                self.clock.as_ref(),
            )
            .await?;
        Ok(profile)
    }

    pub(super) async fn login(
        &self,
        id: AccountProfileId,
        executable: Option<PathBuf>,
        out: &mut (impl Write + Send),
        json: bool,
    ) -> Result<(), Error> {
        let profile = self.profile(id).await?;
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::OAuthRequired);
        }
        let homes = CodexHomeManager::for_router_root(
            &std::path::absolute(&self.root)?,
            self.default_home.clone(),
        )?;
        let ceremony = CeremonyId::new_v7(
            self.clock.utc_now().timestamp_millis().unsigned_abs(),
            entropy()?,
        );
        let (session, challenge) = CodexDeviceLogin::start(
            homes,
            profile,
            self.codex_executable(executable),
            self.clock.clone(),
            ceremony,
            DEVICE_CODE_LIFETIME,
            // Ctrl-C ends this command and its login program together.
            std::future::pending(),
        )
        .await
        .map_err(login_error)?;
        let OnboardingChallenge::DeviceCode {
            verification_uri,
            user_code,
            expires_at_ms,
        } = challenge
        else {
            return Err(Error::LoginFailed);
        };
        if json {
            let output = serde_json::json!({
                "verification_uri": verification_uri,
                "user_code": user_code.as_str(),
                "expires_at_ms": expires_at_ms
            });
            writeln!(out, "{output}")?;
        } else {
            writeln!(
                out,
                "Visit {verification_uri} and enter {}",
                user_code.as_str()
            )?;
        }
        out.flush()?;
        match session.finish().await.map_err(login_error)? {
            switchboard_account_contracts::AuthProbeResult::Authenticated { .. } => Ok(()),
            switchboard_account_contracts::AuthProbeResult::SignedOut
            | switchboard_account_contracts::AuthProbeResult::ReauthRequired { .. }
            | switchboard_account_contracts::AuthProbeResult::PrincipalMismatch { .. }
            | switchboard_account_contracts::AuthProbeResult::Unavailable => {
                Err(Error::LoginFailed)
            }
        }
    }
}

fn login_error(error: codex_account_adapter::CodexAdapterError) -> Error {
    use codex_account_adapter::CodexAdapterError;
    if matches!(error, CodexAdapterError::RequestTimedOut) {
        Error::Timeout
    } else if matches!(error, CodexAdapterError::TransportUnavailable) {
        Error::ChildExited
    } else {
        Error::Adapter(error)
    }
}
