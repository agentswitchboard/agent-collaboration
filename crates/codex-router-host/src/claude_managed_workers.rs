//! The managed Claude endpoint's account port: a worker per profile, each started
//! from the endpoint's own launch under that profile's isolated configuration,
//! and every create, pin and dispatch forwarded to the account runtime.
use crate::{
    ExternalProviderRuntime, HarnessAccountsRuntime,
    built_in_provider_profile::built_in_provider_profile,
    claude_account_startup::{ClaudeUsageFeed, RetiringClaudeDoor},
    external_provider_supervisor::{
        ClaudeCreateHold, ClaudeManagedAccounts, ClaudeManagedBoot, StartedClaudeWorker,
    },
};
use claude_account_adapter::ClaudeLaunchSpec;
use collaboration_protocol::{ProviderBindingIdentity, ProviderKind};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, SessionPinStorePort};
use switchboard_session_events::ProviderSessionEventHub;
use workspace_ids::{PersonId, SessionRef};

/// What every worker of the endpoint shares: the launch before any account
/// configuration, and the endpoint's MCP servers, event hub and clock.
pub(crate) struct ClaudeWorkerTemplate {
    pub(crate) launch: crate::ExternalProviderLaunch,
    pub(crate) servers: Vec<acp_client_runtime::McpHttpServer>,
    pub(crate) hub: Arc<ProviderSessionEventHub>,
    pub(crate) hub_endpoint: message_board::SessionEndpointRef,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) endpoint_id: String,
}

struct ClaudeManagedWorkers {
    accounts: Arc<HarnessAccountsRuntime>,
    owner: PersonId,
    template: ClaudeWorkerTemplate,
}

impl ClaudeManagedWorkers {
    fn session(&self, session: &collaboration_protocol::SessionRef) -> Result<SessionRef, String> {
        Ok(SessionRef {
            machine_id: self.accounts.pins.machine.clone(),
            session_id: String::from(session.session_id.clone())
                .parse()
                .map_err(|_| "the session id is not a Switchboard session id")?,
        })
    }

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
    ) -> Result<StartedClaudeWorker, String> {
        let spec = self
            .accounts
            .prepare_claude_worker_launch(&self.owner, profile)
            .await
            .map_err(|error| error.to_string())?;
        let mut launch = self.template.launch.clone();
        if let Err(error) = crate::apply_claude_launch_spec(&mut launch, &spec) {
            self.fail_start(&spec);
            return Err(error.to_string());
        }
        let clock = self.template.clock.clone();
        let prepared =
            acp_provider_adapters::prepare_claude_launch(launch, |budget| clock.sleep_for(budget))
                .await;
        let runtime = match ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            prepared.launch,
            built_in_provider_profile(ProviderKind::ClaudeCode).model_picker,
            self.template.servers.clone(),
            self.template.hub.clone(),
            self.template.hub_endpoint.clone(),
            Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                prepared.skill_source,
            )),
            self.template.clock.clone(),
        )
        .await
        {
            Ok(runtime) => runtime,
            Err(error) => {
                self.fail_start(&spec);
                return Err(error.to_string());
            }
        };
        runtime
            .set_endpoint_id(self.template.endpoint_id.clone())
            .await;
        if let Err(error) = self.accounts.confirm_claude_startup_door_ready(&spec) {
            self.fail_start(&spec);
            let _stopped =
                crate::external_provider_supervisor::HarnessConnection::shutdown(&runtime).await;
            return Err(error.to_string());
        }
        Ok(StartedClaudeWorker {
            binding: runtime.into_binding(identity),
            epoch: spec.epoch,
            retire_on_drop: Box::new(RetiringClaudeDoor::new(&self.accounts, &spec)),
        })
    }
}

impl ClaudeManagedAccounts for ClaudeManagedWorkers {
    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ClaudeCreateHold, String>> {
        Box::pin(async move {
            let (profile, guard) = self
                .accounts
                .select_claude_profile_for_create(&self.owner, model)
                .await
                .map_err(|error| error.to_string())?;
            Ok(ClaudeCreateHold { profile, guard })
        })
    }

    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> BoxFuture<'_, Result<StartedClaudeWorker, String>> {
        Box::pin(self.start(profile, identity))
    }

    fn bind_created<'a>(
        &'a self,
        session: &'a collaboration_protocol::SessionRef,
        epoch: DoorEpoch,
        hold: ClaudeCreateHold,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let session = self.session(session)?;
            self.accounts
                .pin_created_claude_session(
                    &self.owner,
                    &session,
                    (hold.profile, epoch),
                    &hold.guard,
                )
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn pinned_profile<'a>(
        &'a self,
        session: &'a collaboration_protocol::SessionRef,
    ) -> BoxFuture<'a, Result<Option<AccountProfileId>, String>> {
        Box::pin(async move {
            let session = self.session(session)?;
            self.accounts
                .pins
                .pinned_profile(&session)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn admit_dispatch(
        &self,
        session: &collaboration_protocol::SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), String> {
        let session = self.session(session)?;
        self.accounts
            .admit_claude_pinned_dispatch(&session, profile, epoch)
            .map_err(|error| error.to_string())
    }
}

/// What retires with the managed Claude endpoint: its usage feed, stopped and
/// drained first, then the boot worker's epoch.
pub(crate) struct ClaudeEndpointRetirement {
    usage: Option<ClaudeUsageFeed>,
    boot: RetiringClaudeDoor,
}

impl ClaudeEndpointRetirement {
    pub(crate) async fn retire(self) {
        if let Some(usage) = self.usage {
            usage.stop().await;
        }
        drop(self.boot);
    }
}

/// The boot worker confirmed under `spec`: the endpoint routes sessions under the
/// owner's accounts and feeds their usage into those accounts' health.
pub(crate) fn managed_claude_endpoint(
    accounts: &Arc<HarnessAccountsRuntime>,
    owner: PersonId,
    spec: &ClaudeLaunchSpec,
    template: ClaudeWorkerTemplate,
) -> (ClaudeEndpointRetirement, ClaudeManagedBoot) {
    let usage = ClaudeUsageFeed::install(
        accounts,
        owner.clone(),
        &template.hub,
        template.endpoint_id.clone(),
    );
    let boot = ClaudeManagedBoot {
        accounts: Arc::new(ClaudeManagedWorkers {
            accounts: accounts.clone(),
            owner,
            template,
        }),
        profile: spec.profile_id,
        epoch: spec.epoch,
    };
    (
        ClaudeEndpointRetirement {
            usage,
            boot: RetiringClaudeDoor::new(accounts, spec),
        },
        boot,
    )
}
