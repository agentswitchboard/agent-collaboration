//! Explicit credential writes share the Host's backend and the adapters' profile-bound sealers.
use super::HarnessDefaultHomes;
use crate::{
    HarnessAccountsError,
    harness_accounts_antigravity_compose::compose_antigravity,
    harness_accounts_startup::{
        CLAUDE_EXECUTABLE, HARNESS_TOKEN_CUSTODY, compose_claude, harness_launch_ambient,
        open_harness_backend,
    },
};
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError, HarnessAuthMethod,
};
use switchboard_credential_custody::HarnessToken;

impl HarnessDefaultHomes {
    pub const MAX_CREDENTIAL_BYTES: usize =
        switchboard_credential_custody::MAX_ONBOARDING_SECRET_BYTES;

    pub async fn seal_profile_credential(
        self,
        root: PathBuf,
        profile: &AccountProfile,
        credential: &str,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<(), HarnessAccountsError> {
        if credential.len() > Self::MAX_CREDENTIAL_BYTES
            || credential.trim().is_empty()
            || credential.chars().any(char::is_control)
        {
            return Err(AdapterPortError::NotSupported.into());
        }
        let token = HarnessToken::copy_from(credential).ok_or(AdapterPortError::NotSupported)?;
        let custody_root = root.join(HARNESS_TOKEN_CUSTODY);
        let open = || async {
            let now_ms = clock.utc_now().timestamp_millis();
            tokio::task::spawn_blocking(move || open_harness_backend(custody_root, now_ms))
                .await
                .map_err(|_| AdapterPortError::Unavailable)?
                .map_err(|_| AdapterPortError::Unavailable)
        };
        match (profile.harness, profile.auth_method) {
            (
                AccountHarnessKind::Claude,
                HarnessAuthMethod::SetupToken | HarnessAuthMethod::ApiKey,
            ) => {
                let (backend, store) = open().await?;
                let claude = compose_claude(
                    &root,
                    self.claude,
                    self.router,
                    CLAUDE_EXECUTABLE.into(),
                    clock,
                    backend,
                    store,
                )?;
                if profile.auth_method == HarnessAuthMethod::SetupToken {
                    claude.adapter().seal_setup_token(profile, &token).await?;
                } else {
                    claude.adapter().seal_api_key(profile, &token).await?;
                }
            }
            (AccountHarnessKind::Antigravity, HarnessAuthMethod::ApiKey) => {
                let (backend, store) = open().await?;
                let agy = compose_antigravity(
                    &root,
                    self.gemini,
                    self.router,
                    harness_launch_ambient(),
                    clock,
                    backend,
                    store,
                )?;
                agy.adapter().seal_gemini_api_key(profile, &token).await?;
            }
            (AccountHarnessKind::Claude, HarnessAuthMethod::OAuth)
            | (
                AccountHarnessKind::Antigravity,
                HarnessAuthMethod::OAuth | HarnessAuthMethod::SetupToken,
            )
            | (
                AccountHarnessKind::Codex
                | AccountHarnessKind::Cursor
                | AccountHarnessKind::GrokBuild,
                _,
            ) => return Err(AdapterPortError::NotSupported.into()),
        }
        Ok(())
    }
}
