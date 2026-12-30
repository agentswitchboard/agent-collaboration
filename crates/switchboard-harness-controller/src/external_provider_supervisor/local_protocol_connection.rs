//! Expose an in-process provider through the same controller port as a launched agent.
use super::{ConnectionShutdown, HarnessConnection, PromptRefusal};
use crate::session_owner_lifecycle_reports::SessionHarnessProvider;
use collaboration_protocol::OperationId;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::sync::{Arc, OnceLock};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

type BuildProvider<A> =
    dyn Fn(TaskTracker, Arc<OnceLock<A>>) -> Arc<SessionHarnessProvider> + Send + Sync;

pub struct LocalProtocolConnection<A> {
    approvals: Arc<OnceLock<A>>,
    build: Box<BuildProvider<A>>,
    capabilities: fn() -> CapabilityReport,
    prepare: fn(ProviderTurnInput) -> Result<PreparedPrompt, PromptRefusal>,
    retirement: CancellationToken,
}

impl<A> LocalProtocolConnection<A> {
    pub fn new(
        build: impl Fn(TaskTracker, Arc<OnceLock<A>>) -> Arc<SessionHarnessProvider>
        + Send
        + Sync
        + 'static,
        capabilities: fn() -> CapabilityReport,
        prepare: fn(ProviderTurnInput) -> Result<PreparedPrompt, PromptRefusal>,
        retirement: CancellationToken,
    ) -> Self {
        Self {
            approvals: Arc::default(),
            build: Box::new(build),
            capabilities,
            prepare,
            retirement,
        }
    }

    pub fn attach(&self, attachment: A) {
        self.approvals.get_or_init(|| attachment);
    }
}

impl<A: Send + Sync> HarnessConnection for LocalProtocolConnection<A> {
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        (self.build)(tasks, self.approvals.clone())
    }

    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport> {
        Box::pin(async move { observed.unwrap_or_else(self.capabilities) })
    }

    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async move { (self.prepare)(input) })
    }

    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }
    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        self.retirement.cancel();
        Box::pin(std::future::ready(ConnectionShutdown::Stopped))
    }
}
