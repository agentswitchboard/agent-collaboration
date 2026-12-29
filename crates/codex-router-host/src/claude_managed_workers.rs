//! Claude programs, one per managed account, each under that account's isolated
//! configuration, and the one program for sessions from before accounts.
use crate::{
    ExternalProviderLaunch, HarnessAccountsError, HarnessAccountsRuntime,
    external_provider_supervisor::{OlderSessionsBoot, OlderStart},
    managed_worker_start::{AccountProgram, PreparedProgram, WorkerTemplate, start_failure},
};
use acp_client_runtime::{INITIALIZE_TIMEOUT, ProviderBehavior, StartWait};
use claude_account_adapter::{ClaudeAdapterError, ClaudeLaunchSpec};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId, DoorEpoch};
use switchboard_account_controller::StartAttemptError;
use workspace_ids::PersonId;

pub(crate) struct ClaudeProgram {
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) owner: PersonId,
}

/// Qualify a launch, so that Claude also tells which skills a session has.
pub(crate) async fn qualified(
    launch: ExternalProviderLaunch,
    clock: &dyn router_clock::RuntimeClock,
    personal: Option<&Arc<switchboard_harness_setup::PersonalSettings>>,
) -> (ExternalProviderLaunch, Arc<dyn ProviderBehavior>) {
    let prepared =
        acp_provider_adapters::prepare_claude_launch(launch, |budget| clock.sleep_for(budget))
            .await;
    match &prepared.qualification {
        Ok(identity) => tracing::info!(
            node = %identity.node.display(), node_version = %identity.node_version,
            library = %identity.library.display(), sdk = %identity.sdk.display(),
            "qualified Claude ACP metadata launch"
        ),
        Err(reason) => tracing::debug!(?reason, "Claude skill metadata launch is unqualified"),
    }
    let mut behavior = acp_provider_adapters::ClaudeAcpBehavior::new(prepared.skill_source);
    if let Some(personal) = personal.cloned() {
        behavior =
            behavior.beside(move || switchboard_harness_setup::plain_claude_servers(&personal));
    }
    (prepared.launch, Arc::new(behavior))
}

/// Checking the account needs its program and its folder, which can fail for a moment.
/// Every other answer is about the account, and stays the same.
fn refused_or_failed(error: &HarnessAccountsError) -> StartAttemptError<String> {
    if matches!(
        error,
        HarnessAccountsError::ClaudeAdapter(
            ClaudeAdapterError::CliTimedOut
                | ClaudeAdapterError::DirectoryLockBusy
                | ClaudeAdapterError::DoorUnavailable
                | ClaudeAdapterError::Io(_)
        )
    ) {
        StartAttemptError::Failed(error.to_string())
    } else {
        StartAttemptError::Refused(error.to_string())
    }
}

impl AccountProgram for ClaudeProgram {
    const HARNESS: AccountHarnessKind = AccountHarnessKind::Claude;
    type Spec = ClaudeLaunchSpec;
    fn prepare(
        &self,
        profile: AccountProfileId,
    ) -> BoxFuture<'_, Result<ClaudeLaunchSpec, StartAttemptError<String>>> {
        Box::pin(async move {
            self.accounts
                .prepare_claude_worker_launch(&self.owner, profile)
                .await
                .map_err(|error| refused_or_failed(&error))
        })
    }
    fn launch<'a>(
        &'a self,
        template: &'a WorkerTemplate,
        spec: &'a ClaudeLaunchSpec,
    ) -> BoxFuture<'a, Result<PreparedProgram, String>> {
        Box::pin(async move {
            let mut launch = template.launch.clone();
            crate::apply_claude_launch_spec(&mut launch, spec)
                .map_err(|error| error.to_string())?;
            // An account's own settings have no server of the Router's.
            Ok(qualified(launch, template.clock.as_ref(), None).await)
        })
    }
    fn epoch(spec: &ClaudeLaunchSpec) -> DoorEpoch {
        spec.epoch
    }
    fn confirm(&self, spec: &ClaudeLaunchSpec) -> Result<(), String> {
        self.accounts
            .confirm_claude_worker_ready(spec)
            .map_err(|error| error.to_string())
    }
    fn fail(&self, spec: &ClaudeLaunchSpec) -> Result<(), String> {
        self.accounts
            .record_claude_worker_start_failure(spec.profile_id, spec.epoch)
            .map_err(|error| error.to_string())
    }
}

/// The program for sessions from before accounts, on the Mac's own Claude settings. It
/// keeps the handshake limit such sessions have always had.
pub(crate) fn older_claude_sessions(
    template: &WorkerTemplate,
    launch: Result<ExternalProviderLaunch, String>,
    personal: Option<&Arc<switchboard_harness_setup::PersonalSettings>>,
) -> OlderSessionsBoot {
    OlderSessionsBoot::Claude(launch.map(|launch| {
        let template = WorkerTemplate {
            launch,
            ..template.clone()
        };
        let personal = personal.cloned();
        let start: OlderStart = Arc::new(move |identity| {
            let (template, personal) = (template.clone(), personal.clone());
            Box::pin(async move {
                let (launch, behavior) = qualified(
                    template.launch.clone(),
                    template.clock.as_ref(),
                    personal.as_ref(),
                )
                .await;
                let wait = StartWait::AtMost(INITIALIZE_TIMEOUT);
                Ok(template
                    .run(launch, behavior, wait)
                    .await
                    .map_err(|error| start_failure(&error))?
                    .into_binding(identity))
            })
        });
        start
    }))
}
