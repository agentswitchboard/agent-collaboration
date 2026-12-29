//! Starts the program of one managed account, the same way for every harness: prepare the
//! account's launch, run the program, and confirm its door only once it is ready.
use crate::{
    ExternalProviderLaunch, ExternalProviderRuntime, HarnessAccountsRuntime,
    built_in_provider_profile::built_in_provider_profile,
    external_provider_supervisor::{
        ExternalProviderBinding, ManagedWorkerStarter, WorkerStartFuture,
    },
    provider_endpoint_capabilities::published_capabilities,
};
use acp_client_runtime::{
    ExternalProviderAdmission, ExternalProviderRuntimeError, ProviderBehavior, StartWait,
};
use collaboration_protocol::{
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderKind,
};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId, DoorEpoch};
use switchboard_account_controller::{StartAttemptError, WorkerPoolError};
use switchboard_session_events::ProviderSessionEventHub;
use tokio_util::sync::CancellationToken;

/// What every program of an endpoint shares: the launch before any account is applied to
/// it, and the endpoint's MCP servers, event hub and clock.
#[derive(Clone)]
pub(crate) struct WorkerTemplate {
    pub(crate) provider: ProviderKind,
    pub(crate) launch: ExternalProviderLaunch,
    pub(crate) servers: Vec<acp_client_runtime::McpHttpServer>,
    pub(crate) hub: Arc<ProviderSessionEventHub>,
    pub(crate) hub_endpoint: message_board::SessionEndpointRef,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) endpoint_id: String,
    /// Whether the Router offers its MCP servers over its own bridge program.
    pub(crate) has_stdio_bridge: bool,
}

impl WorkerTemplate {
    pub(crate) async fn run(
        &self,
        launch: ExternalProviderLaunch,
        behavior: Arc<dyn ProviderBehavior>,
        wait: StartWait,
    ) -> Result<ExternalProviderRuntime, ExternalProviderRuntimeError> {
        let runtime = ExternalProviderRuntime::initialize_with_hub_and_wait(
            launch,
            built_in_provider_profile(self.provider).model_picker,
            wait,
            self.servers.clone(),
            self.hub.clone(),
            self.hub_endpoint.clone(),
            behavior,
            self.clock.clone(),
        )
        .await?;
        runtime.set_endpoint_id(self.endpoint_id.clone()).await;
        Ok(runtime)
    }
}

/// The endpoint published what the program could do when the Host started. The program can
/// be replaced since then, and one that can do less must not serve.
fn missing_capability(
    published: &ProviderCapabilities,
    admission: &ExternalProviderAdmission,
    has_stdio_bridge: bool,
) -> Option<String> {
    let now = match published_capabilities(admission, has_stdio_bridge) {
        Ok(now) => supported(&now),
        Err(error) => return Some(error.to_string()),
    };
    let missing: Vec<_> = supported(published)
        .into_iter()
        .filter(|name| !now.contains(name))
        .map(|name| format!("{name:?}"))
        .collect();
    (!missing.is_empty()).then(|| {
        format!(
            "the program can no longer do what it could when the Router started: {}. Install a version that can, or restart the Router",
            missing.join(", ")
        )
    })
}

fn supported(capabilities: &ProviderCapabilities) -> Vec<ProviderCapabilityName> {
    Vec::from(capabilities.clone())
        .into_iter()
        .filter(|capability: &ProviderCapability| {
            capability.status == ProviderCapabilityStatus::Supported
        })
        .map(|capability| capability.name)
        .collect()
}

/// A program that cannot be run at all is missing, and trying again would not change
/// that. Any other failure may pass.
pub(crate) fn start_failure(error: &ExternalProviderRuntimeError) -> StartAttemptError<String> {
    if matches!(error, ExternalProviderRuntimeError::Launch(_)) {
        StartAttemptError::Refused(error.to_string())
    } else {
        StartAttemptError::Failed(error.to_string())
    }
}

/// A program's launch, and how to speak with it.
pub(crate) type PreparedProgram = (ExternalProviderLaunch, Arc<dyn ProviderBehavior>);

/// How one harness launches its program under an account.
pub(crate) trait AccountProgram: Send + Sync {
    const HARNESS: AccountHarnessKind;
    /// The launch of one account on one epoch. Its door waits in Starting.
    type Spec: Send + Sync;
    fn prepare(
        &self,
        profile: AccountProfileId,
    ) -> BoxFuture<'_, Result<Self::Spec, StartAttemptError<String>>>;
    /// The program's launch under the account.
    fn launch<'a>(
        &'a self,
        template: &'a WorkerTemplate,
        spec: &'a Self::Spec,
    ) -> BoxFuture<'a, Result<PreparedProgram, String>>;
    fn epoch(spec: &Self::Spec) -> DoorEpoch;
    /// The program is ready: its door may serve.
    fn confirm(&self, spec: &Self::Spec) -> Result<(), String>;
    /// The program did not start: its door pauses, and is started anew.
    fn fail(&self, spec: &Self::Spec) -> Result<(), String>;
}

pub(crate) struct ManagedWorkers<P> {
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) program: P,
    pub(crate) template: WorkerTemplate,
}

/// The door of a start that is running. It fails unless the start is confirmed, also when
/// the start is dropped.
struct StartingDoor<'a, P: AccountProgram> {
    program: &'a P,
    spec: P::Spec,
    confirmed: bool,
}
impl<P: AccountProgram> Drop for StartingDoor<'_, P> {
    fn drop(&mut self) {
        if !self.confirmed
            && let Err(error) = self.program.fail(&self.spec)
        {
            tracing::warn!(%error, "an account door could not record its failed start");
        }
    }
}

impl<P: AccountProgram> ManagedWorkers<P> {
    async fn start(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
        stopping: CancellationToken,
    ) -> Result<(ExternalProviderBinding, DoorEpoch), StartAttemptError<String>> {
        let refused = StartAttemptError::Refused;
        let mut door = StartingDoor {
            spec: self.program.prepare(profile).await?,
            program: &self.program,
            confirmed: false,
        };
        let (launch, behavior) = self
            .program
            .launch(&self.template, &door.spec)
            .await
            .map_err(refused)?;
        let runtime = self
            .template
            .run(launch, behavior, StartWait::UntilStopped(stopping))
            .await
            .map_err(|error| start_failure(&error))?;
        let ready = missing_capability(
            &identity.capabilities,
            runtime.admission(),
            self.template.has_stdio_bridge,
        )
        .map_or_else(|| self.program.confirm(&door.spec), Err);
        if let Err(reason) = ready {
            crate::HarnessConnection::shutdown(&runtime)
                .await
                .logged(&self.template.endpoint_id);
            return Err(refused(reason));
        }
        door.confirmed = true;
        let epoch = P::epoch(&door.spec);
        let mut binding = runtime.into_binding(identity);
        binding.bind_account(&self.accounts, P::HARNESS, profile, epoch);
        Ok((binding, epoch))
    }
}

impl<P: AccountProgram> ManagedWorkerStarter for ManagedWorkers<P> {
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
        stopping: CancellationToken,
    ) -> WorkerStartFuture<'_> {
        Box::pin(async move {
            self.start(profile, identity, stopping)
                .await
                .map_err(|error| error.map_refusal(WorkerPoolError::Accounts))
        })
    }
}

#[cfg(test)]
#[path = "managed_worker_start_test.rs"]
mod tests;
