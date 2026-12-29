//! Antigravity programs, one `agy acp` per managed account, each on that account's own
//! Gemini folder.
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime,
    harness_accounts_antigravity::apply_antigravity_launch_spec,
    managed_worker_start::{AccountProgram, PreparedProgram, WorkerTemplate},
};
use acp_client_runtime::ProviderBehavior;
use antigravity_account_adapter::{AntigravityAdapterError, AntigravityLaunchSpec};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId, DoorEpoch};
use switchboard_account_controller::StartAttemptError;
use workspace_ids::PersonId;

pub(crate) struct AntigravityProgram {
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) owner: PersonId,
}

/// A program on the person's own settings: their rules, as they are when a tool is called.
pub(crate) fn on_personal_settings(
    personal: Option<&Arc<switchboard_harness_setup::PersonalSettings>>,
) -> acp_provider_adapters::AntigravityAcpBehavior {
    let behavior = acp_provider_adapters::AntigravityAcpBehavior::default();
    let Some(personal) = personal.cloned() else {
        return behavior;
    };
    behavior.reading_settings(move || {
        switchboard_harness_setup::antigravity_rules_in(&personal)
            .inspect_err(|problem| {
                tracing::warn!(%problem, "the person answers for the Router's tools in Antigravity");
            })
            .ok()
    })
}

/// Checking the account needs its program and its folder, which can fail for a moment.
/// Every other answer is about the account, and stays the same.
fn refused_or_failed(error: &HarnessAccountsError) -> StartAttemptError<String> {
    if matches!(
        error,
        HarnessAccountsError::AntigravityAdapter(
            AntigravityAdapterError::CliTimedOut
                | AntigravityAdapterError::DirectoryLockBusy
                | AntigravityAdapterError::DoorUnavailable
                | AntigravityAdapterError::Io(_)
        )
    ) {
        StartAttemptError::Failed(error.to_string())
    } else {
        StartAttemptError::Refused(error.to_string())
    }
}

impl AccountProgram for AntigravityProgram {
    const HARNESS: AccountHarnessKind = AccountHarnessKind::Antigravity;
    type Spec = AntigravityLaunchSpec;
    fn prepare(
        &self,
        profile: AccountProfileId,
    ) -> BoxFuture<'_, Result<AntigravityLaunchSpec, StartAttemptError<String>>> {
        Box::pin(async move {
            self.accounts
                .prepare_antigravity_worker_launch(&self.owner, profile)
                .await
                .map_err(|error| refused_or_failed(&error))
        })
    }
    fn launch<'a>(
        &'a self,
        template: &'a WorkerTemplate,
        spec: &'a AntigravityLaunchSpec,
    ) -> BoxFuture<'a, Result<PreparedProgram, String>> {
        Box::pin(async move {
            let mut launch = template.launch.clone();
            apply_antigravity_launch_spec(&mut launch, spec).map_err(|error| error.to_string())?;
            // The key goes to the program in its own message, never in the environment.
            let behavior = spec.acp_api_key().map_or_else(
                acp_provider_adapters::AntigravityAcpBehavior::default,
                acp_provider_adapters::AntigravityAcpBehavior::with_api_key,
            );
            let settings = spec.settings().map_err(|error| error.to_string())?;
            let behavior = behavior.with_settings(settings);
            Ok((launch, Arc::new(behavior) as Arc<dyn ProviderBehavior>))
        })
    }
    fn epoch(spec: &AntigravityLaunchSpec) -> DoorEpoch {
        spec.epoch
    }
    fn confirm(&self, spec: &AntigravityLaunchSpec) -> Result<(), String> {
        self.accounts
            .confirm_antigravity_worker_ready(spec)
            .map_err(|error| error.to_string())
    }
    fn fail(&self, spec: &AntigravityLaunchSpec) -> Result<(), String> {
        self.accounts
            .record_antigravity_worker_start_failure(spec.profile_id, spec.epoch)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "antigravity_managed_workers_test.rs"]
mod tests;
