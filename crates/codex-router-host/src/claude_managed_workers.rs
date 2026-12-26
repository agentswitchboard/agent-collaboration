//! The managed Claude endpoint's workers: one per profile, each started from the
//! endpoint's own launch under that profile's isolated configuration.
use crate::{
    ExternalProviderRuntime, HarnessAccountsError, HarnessAccountsRuntime,
    built_in_provider_profile::built_in_provider_profile,
    claude_account_startup::ClaudeUsageFeed,
    external_provider_supervisor::{
        ClaudeManagedBoot, ClaudeWorkerStarter, ExternalProviderBinding, WorkerStartFuture,
    },
    harness_accounts_managed::ManagedHarnessAccounts,
};
use acp_client_runtime::ExternalProviderRuntimeError;
use claude_account_adapter::{ClaudeAdapterError, ClaudeLaunchSpec};
use collaboration_protocol::{ProviderBindingIdentity, ProviderKind};
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_account_controller::{StartAttemptError, WorkerPoolError};
use switchboard_session_events::ProviderSessionEventHub;
use tokio_util::sync::CancellationToken;
use workspace_ids::PersonId;

/// What every worker of the endpoint shares: the launch before any account
/// configuration, and the endpoint's MCP servers, event hub and clock.
#[derive(Clone)]
pub(crate) struct ClaudeWorkerTemplate {
    pub(crate) launch: crate::ExternalProviderLaunch,
    pub(crate) servers: Vec<acp_client_runtime::McpHttpServer>,
    pub(crate) hub: Arc<ProviderSessionEventHub>,
    pub(crate) hub_endpoint: message_board::SessionEndpointRef,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) endpoint_id: String,
}

impl ClaudeWorkerTemplate {
    async fn initialize(
        &self,
        launch: crate::ExternalProviderLaunch,
    ) -> Result<ExternalProviderRuntime, ExternalProviderRuntimeError> {
        let clock = self.clock.clone();
        let prepared =
            acp_provider_adapters::prepare_claude_launch(launch, |budget| clock.sleep_for(budget))
                .await;
        let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            prepared.launch,
            built_in_provider_profile(ProviderKind::ClaudeCode).model_picker,
            self.servers.clone(),
            self.hub.clone(),
            self.hub_endpoint.clone(),
            Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                prepared.skill_source,
            )),
            self.clock.clone(),
        )
        .await?;
        runtime.set_endpoint_id(self.endpoint_id.clone()).await;
        Ok(runtime)
    }
}

struct ClaudeManagedWorkers {
    accounts: Arc<HarnessAccountsRuntime>,
    owner: PersonId,
    template: ClaudeWorkerTemplate,
}

impl ClaudeManagedWorkers {
    fn fail_start(&self, spec: &ClaudeLaunchSpec) {
        if let Err(error) = self
            .accounts
            .fail_claude_door_start(spec.profile_id, spec.epoch)
        {
            tracing::warn!(%error, "the Claude account door could not record its failed start");
        }
    }

    async fn start(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> Result<(ExternalProviderBinding, DoorEpoch), StartAttemptError<WorkerPoolError>> {
        let spec = self
            .accounts
            .prepare_claude_worker_launch(&self.owner, profile)
            .await
            .map_err(refused_or_failed)?;
        let mut launch = self.template.launch.clone();
        if let Err(error) = crate::apply_claude_launch_spec(&mut launch, &spec) {
            self.fail_start(&spec);
            return Err(refused(error));
        }
        let runtime = match self.template.initialize(launch).await {
            Ok(runtime) => runtime,
            Err(error) => {
                self.fail_start(&spec);
                // The ACP client ends a handshake after its own fifteen seconds. That
                // program was slow, not broken, and five more tries would not be quicker.
                return Err(match error {
                    ExternalProviderRuntimeError::InitializeTimeout => refused(error),
                    error => start_failure(error).map_refusal(WorkerPoolError::Accounts),
                });
            }
        };
        if let Err(error) = self.accounts.confirm_claude_startup_door_ready(&spec) {
            self.fail_start(&spec);
            let _stopped =
                crate::external_provider_supervisor::HarnessConnection::shutdown(&runtime).await;
            return Err(refused(error));
        }
        let mut binding = runtime.into_binding(identity);
        binding.bind_account_login(&self.accounts, spec.profile_id, spec.epoch);
        Ok((binding, spec.epoch))
    }
}

fn refused(error: impl std::fmt::Display) -> StartAttemptError<WorkerPoolError> {
    StartAttemptError::Refused(WorkerPoolError::Accounts(error.to_string()))
}

/// A program that cannot be run at all is missing, and trying again would not change
/// that. Any other failure may pass.
fn start_failure(error: ExternalProviderRuntimeError) -> StartAttemptError<String> {
    if matches!(error, ExternalProviderRuntimeError::Launch(_)) {
        StartAttemptError::Refused(error.to_string())
    } else {
        StartAttemptError::Failed(error.to_string())
    }
}

/// Checking the account needs its program and its folder, which can fail for a moment.
/// Every other answer is about the account, and stays the same.
fn refused_or_failed(error: HarnessAccountsError) -> StartAttemptError<WorkerPoolError> {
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
        refused(error)
    }
}

impl ClaudeWorkerStarter for ClaudeManagedWorkers {
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> WorkerStartFuture<'_> {
        Box::pin(self.start(profile, identity))
    }
}

/// The boot worker confirmed under `spec`: the endpoint runs its sessions under the
/// owner's accounts and feeds their usage into those accounts' health. The feed
/// stops when the endpoint does.
pub(crate) fn managed_claude_endpoint(
    accounts: &Arc<HarnessAccountsRuntime>,
    owner: PersonId,
    spec: &ClaudeLaunchSpec,
    template: ClaudeWorkerTemplate,
    older_launch: Result<crate::ExternalProviderLaunch, String>,
) -> (Option<ClaudeUsageFeed>, ClaudeManagedBoot) {
    let usage = ClaudeUsageFeed::install(
        accounts,
        owner.clone(),
        &template.hub,
        template.endpoint_id.clone(),
    );
    let older = older_launch.map(|launch| {
        Arc::new(ClaudeWorkerTemplate {
            launch,
            ..template.clone()
        })
    });
    let calls = Arc::new(ManagedHarnessAccounts::new(
        accounts.clone(),
        accounts.claude.clone(),
        owner.clone(),
        template.clock.clone(),
    ));
    let workers = Arc::new(ClaudeManagedWorkers {
        accounts: accounts.clone(),
        owner,
        template,
    });
    let boot = ClaudeManagedBoot {
        clock: workers.template.clock.clone(),
        older: older.map(|template| {
            let start = Arc::new(
                move |identity| -> futures_util::future::BoxFuture<
                    'static,
                    Result<ExternalProviderBinding, StartAttemptError<String>>,
                > {
                    let template = template.clone();
                    Box::pin(async move {
                        Ok(template
                            .initialize(template.launch.clone())
                            .await
                            .map_err(start_failure)?
                            .into_binding(identity))
                    })
                },
            );
            start as _
        }),
        accounts: calls,
        fences: accounts.claude.fences(),
        plugins: crate::claude_workspace_plugins::ClaudeWorkspacePlugins {
            coordinator: accounts.claude.clone(),
            pins: accounts.pins.clone(),
        },
        starter: workers,
        machine: accounts.pins.machine.clone(),
        profile: spec.profile_id,
        epoch: spec.epoch,
        retired: CancellationToken::new(),
    };
    (usage, boot)
}
