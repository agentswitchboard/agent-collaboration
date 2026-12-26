//! The managed Claude endpoint's account port: a worker per profile, each started
//! from the endpoint's own launch under that profile's isolated configuration,
//! and every create, pin and dispatch forwarded to the account runtime.
use crate::{
    ExternalProviderRuntime, HarnessAccountsRuntime,
    built_in_provider_profile::built_in_provider_profile,
    claude_account_startup::ClaudeUsageFeed,
    external_provider_supervisor::{
        ClaudeManagedBoot, ClaudeWorkerStarter, ExternalProviderBinding,
    },
};
use claude_account_adapter::{
    ClaudeLaunchSpec, ClaudeManagedAccounts, ClaudePoolError, ClaudePoolFuture,
};
use collaboration_protocol::{ProviderBindingIdentity, ProviderKind};
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_account_controller::{PendingSessionReservation, ReservationGuard};
use switchboard_session_events::ProviderSessionEventHub;
use tokio_util::sync::CancellationToken;
use workspace_ids::{PersonId, SessionRef};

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
    ) -> Result<ExternalProviderRuntime, String> {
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
        .await
        .map_err(|error| error.to_string())?;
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
    ) -> Result<(ExternalProviderBinding, DoorEpoch), ClaudePoolError> {
        let spec = self
            .accounts
            .prepare_claude_worker_launch(&self.owner, profile)
            .await
            .map_err(refused)?;
        let mut launch = self.template.launch.clone();
        if let Err(error) = crate::apply_claude_launch_spec(&mut launch, &spec) {
            self.fail_start(&spec);
            return Err(error.into());
        }
        let runtime = match self.template.initialize(launch).await {
            Ok(runtime) => runtime,
            Err(error) => {
                self.fail_start(&spec);
                return Err(refused(error));
            }
        };
        if let Err(error) = self.accounts.confirm_claude_startup_door_ready(&spec) {
            self.fail_start(&spec);
            let _stopped =
                crate::external_provider_supervisor::HarnessConnection::shutdown(&runtime).await;
            return Err(error.into());
        }
        let mut binding = runtime.into_binding(identity);
        binding.bind_account_login(&self.accounts, spec.profile_id, spec.epoch);
        Ok((binding, spec.epoch))
    }
}

fn refused(error: impl std::fmt::Display) -> ClaudePoolError {
    ClaudePoolError::Accounts(error.to_string())
}

impl ClaudeWorkerStarter for ClaudeManagedWorkers {
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> ClaudePoolFuture<'_, (ExternalProviderBinding, DoorEpoch)> {
        Box::pin(self.start(profile, identity))
    }
}

impl ClaudeManagedAccounts for ClaudeManagedWorkers {
    type Pending = PendingSessionReservation;
    type Guard = ReservationGuard;

    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, PendingSessionReservation)> {
        Box::pin(async move {
            self.accounts
                .select_claude_profile_for_create(&self.owner, model)
                .await
                .map_err(refused)
        })
    }
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        epoch: DoorEpoch,
        pending: PendingSessionReservation,
    ) -> ClaudePoolFuture<'a, ReservationGuard> {
        Box::pin(async move {
            #[cfg(feature = "runtime-test-support")]
            if let Some(gate) = self.accounts.wait_for_unplaced_commands.get() {
                gate.notified().await;
            }
            self.accounts
                .pin_created_claude_session(&self.owner, session, epoch, pending)
                .await
                .map_err(refused)
        })
    }
    fn create_settled(&self, session: &SessionRef) {
        if let Some(notify) = self.accounts.creation_settled.get() {
            notify(session);
        }
    }
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> ClaudePoolFuture<'a, (AccountProfileId, ReservationGuard)> {
        Box::pin(async move {
            self.accounts
                .acquire_pinned_claude_session(&self.owner, session)
                .await
                .map_err(refused)
        })
    }
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        model: switchboard_account_contracts::PinnedModelLimit<'static>,
    ) -> ClaudePoolFuture<'a, ()> {
        Box::pin(async move {
            self.accounts
                .admit_claude_pinned_dispatch(&self.owner, session, profile, epoch, model)
                .await
                .map_err(refused)
        })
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
                    Result<ExternalProviderBinding, String>,
                > {
                    let template = template.clone();
                    Box::pin(async move {
                        Ok(template
                            .initialize(template.launch.clone())
                            .await?
                            .into_binding(identity))
                    })
                },
            );
            start as _
        }),
        accounts: workers.clone(),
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
