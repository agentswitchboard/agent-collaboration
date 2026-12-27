#![deny(clippy::wildcard_enum_match_arm)]
#[path = "harness_credential_sealing.rs"]
mod credential_sealing;
use crate::HarnessAccountsError;
use codex_account_adapter::CodexHomeManager;
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{AccountHarnessKind, AccountProfile, AdapterPortError};
use switchboard_harness_baseline::RouterEndpoints;

/// The person's own provider homes. The Router never manages, writes or overlaps them.
#[derive(Clone, Debug)]
pub struct HarnessDefaultHomes {
    pub codex: PathBuf,
    pub claude: PathBuf,
    /// Antigravity reads user configuration here and runs from a separate profile directory.
    pub gemini: PathBuf,
    /// The running Router, when it is known. Its servers go into a Codex profile, and are left
    /// out of what the other profiles copy.
    pub router: Option<RouterEndpoints>,
}

impl HarnessDefaultHomes {
    pub async fn with_wait_reporter<F: Future>(
        report: impl Fn(&str) + Send + Sync + 'static,
        work: F,
    ) -> F::Output {
        switchboard_account_profile_lock::ProfileLocks::with_wait_reporter(report, work).await
    }

    /// `~/.codex` pairs with `~/.claude` and `~/.gemini`.
    pub fn beside_codex_home(codex_home: &Path) -> std::io::Result<Self> {
        let home = codex_home
            .parent()
            .ok_or_else(|| std::io::Error::other("Codex home has no parent for sibling homes"))?;
        Ok(Self {
            codex: codex_home.to_owned(),
            claude: home.join(".claude"),
            gemini: home.join(".gemini"),
            router: None,
        })
    }

    #[must_use]
    pub fn with_router(mut self, router: RouterEndpoints) -> Self {
        self.router = Some(router);
        self
    }

    /// Compile local files under the adapter's profile lock without loading credentials.
    pub async fn prepare_profile_home(
        self,
        root: PathBuf,
        profile: &AccountProfile,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<(), HarnessAccountsError> {
        self.sync_profile(root, profile, clock).await.map(drop)
    }

    /// Explicit sync returns individual workspace results to the command.
    pub async fn sync_profile(
        self,
        root: PathBuf,
        profile: &AccountProfile,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<
        switchboard_workspace_extensions::skill_projection::WorkspaceResults,
        HarnessAccountsError,
    > {
        Ok(match profile.harness {
            AccountHarnessKind::Codex => {
                CodexHomeManager::for_router_root(&root, self.codex)?
                    .with_router(self.router)
                    .sync_profile_with_retry(
                        profile,
                        switchboard_account_contracts::WaitEnd::UntilFree,
                        clock.as_ref(),
                    )
                    .await?
                    .workspaces
            }
            AccountHarnessKind::Claude => {
                claude_account_adapter::sync_profile_home(
                    &root,
                    self.claude,
                    self.router,
                    profile,
                    switchboard_account_contracts::WaitEnd::UntilFree,
                    clock.as_ref(),
                )
                .await?
            }
            AccountHarnessKind::Antigravity => {
                antigravity_account_adapter::sync_profile_home(
                    &root,
                    self.gemini,
                    self.router,
                    profile,
                    switchboard_account_contracts::WaitEnd::UntilFree,
                    &crate::harness_accounts_antigravity_compose::RuntimeClockPort(clock),
                )
                .await?
            }
            AccountHarnessKind::Cursor | AccountHarnessKind::GrokBuild => {
                return Err(AdapterPortError::NotSupported.into());
            }
        })
    }
}

#[cfg(test)]
#[path = "harness_default_homes_test.rs"]
mod tests;
