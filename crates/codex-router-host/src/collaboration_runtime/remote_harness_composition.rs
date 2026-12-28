//! Supply the registered Mac executor with the same controllers as local work.
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    external_provider_supervisor::unavailable_failure,
    provider_acp_session_loading::{ProviderSessionLoadOutcome, ensure_provider_session_loaded},
};
use collaboration_contracts::{LoadPolicy, ProviderConversationBackend};
use collaboration_protocol::{
    ConversationBindingIdentity, ConversationOperationFailure, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest,
    ConversationOutputUnavailableReason, ConversationPromptRequest, MessageText, OperationId,
    PositiveSeconds, SessionRef,
};
use collaboration_runtime::{ManagedPromptOutcome, NativeScheduledPromptRunner};
use std::sync::Arc;
use switchboard_session_registration::remote_session_runtime::{
    NativeAnswer, RemoteHarnessPort, RuntimeFuture,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

type Release = Box<dyn Fn(&SessionRef) + Send + Sync>;
pub(super) struct HostRemoteHarness {
    pub(super) supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub(super) store: Option<Arc<Mutex<ProviderOperationStore>>>,
    pub(super) ownership: Option<Arc<dyn LiveSessionOwnershipCheck>>,
    pub(super) native: NativeScheduledPromptRunner,
    pub(super) codex: Option<Arc<super::super::managed_codex_composition::CodexCreateAdapter>>,
    pub(super) release: Release,
    pub(super) retire: Release,
}

impl RemoteHarnessPort for HostRemoteHarness {
    fn close_reversible(&self, target: SessionRef) -> RuntimeFuture<'_, ()> {
        (self.release)(&target);
        match &self.supervisor {
            Some(owner) => owner.reversible_close_callback()(target),
            None => Box::pin(std::future::ready(())),
        }
    }
    fn retire(&self, target: SessionRef) -> RuntimeFuture<'_, ()> {
        (self.retire)(&target);
        match &self.supervisor {
            Some(owner) => owner.retirement_callback()(target),
            None => Box::pin(std::future::ready(())),
        }
    }
    fn reopen(&self, target: SessionRef) -> RuntimeFuture<'_, ()> {
        match &self.supervisor {
            Some(owner) => owner.reopen_callback()(target),
            None => Box::pin(std::future::ready(())),
        }
    }
    fn load(&self, target: SessionRef) -> RuntimeFuture<'_, bool> {
        Box::pin(async move {
            let (Some(supervisor), Some(store), Some(ownership)) =
                (&self.supervisor, &self.store, &self.ownership)
            else {
                return false;
            };
            matches!(
                ensure_provider_session_loaded(
                    supervisor,
                    store,
                    ownership.as_ref(),
                    &target,
                    LoadPolicy::MayLoad
                )
                .await,
                ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded
            )
        })
    }
    fn submit(
        &self,
        request: ConversationPromptRequest,
    ) -> RuntimeFuture<'_, Result<ConversationOperationSubmission, ConversationOperationFailure>>
    {
        match &self.supervisor {
            Some(owner) => owner.prompt(request),
            None => Box::pin(std::future::ready(Err(unavailable_failure(
                request.operation_id,
                Some(request.target),
            )))),
        }
    }
    fn wait(
        &self,
        operation_id: OperationId,
    ) -> RuntimeFuture<'_, Result<ConversationOperationWaitOutput, ConversationOperationFailure>>
    {
        Box::pin(async move {
            let Some(owner) = &self.supervisor else {
                return Err(unavailable_failure(operation_id, None));
            };
            // The waiter wakes on the controller's settlement notification, independently of the caller's timeout.
            let timeout_seconds = PositiveSeconds::try_from(31_536_000)
                .map_err(|_| unavailable_failure(operation_id.clone(), None))?;
            Ok(owner
                .wait(ConversationOperationWaitRequest {
                    operation_id,
                    timeout_seconds,
                })
                .await?
                .output)
        })
    }
    fn native_binding(&self, target: &SessionRef) -> Option<ConversationBindingIdentity> {
        let adapter = self.codex.as_ref()?;
        if target.endpoint != adapter.endpoint {
            return None;
        }
        let generation = adapter.gate.acquire().ok()?.generation().clone();
        Some(ConversationBindingIdentity::CodexAcp {
            endpoint: adapter.endpoint.clone(),
            generation,
            listener_path: adapter
                .service_directory
                .join("codex-acp.sock")
                .to_str()?
                .to_owned()
                .try_into()
                .ok()?,
        })
    }
    fn native_prompt(
        &self,
        target: SessionRef,
        text: MessageText,
        effort: Option<String>,
    ) -> RuntimeFuture<'_, NativeAnswer> {
        Box::pin(async move {
            match self
                .native
                .run_managed_prompt(
                    &String::from(target.session_id),
                    text.as_str(),
                    effort.as_deref(),
                )
                .await
            {
                ManagedPromptOutcome::Completed(text) => NativeAnswer::Completed(text),
                ManagedPromptOutcome::Unavailable(
                    ConversationOutputUnavailableReason::OutputLimitExceeded,
                ) => NativeAnswer::LimitExceeded,
                ManagedPromptOutcome::Unavailable(_) | ManagedPromptOutcome::Unknown => {
                    NativeAnswer::Unknown
                }
                ManagedPromptOutcome::Failed(message) => NativeAnswer::Failed(message.to_owned()),
            }
        })
    }
}
