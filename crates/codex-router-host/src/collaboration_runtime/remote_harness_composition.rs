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
    NativeAnswer, RemoteHarnessPort, RemoteReplyLogPort, RuntimeFuture,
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
    fn native_binding<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> RuntimeFuture<'a, Option<ConversationBindingIdentity>> {
        Box::pin(async move {
            let adapter = self.codex.as_ref()?;
            if target.endpoint != adapter.endpoint {
                return None;
            }
            let backend = adapter
                .codex_servers
                .for_session(target, collaboration_runtime::CodexBackendUse::Dispatch)
                .await
                .ok()?;
            let generation = backend.gate.acquire().ok()?.generation().clone();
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
        })
    }
    fn native_prompt(
        &self,
        target: SessionRef,
        text: MessageText,
        effort: Option<String>,
    ) -> RuntimeFuture<'_, NativeAnswer> {
        Box::pin(async move {
            let (outcome, turn) = self
                .native
                .run_managed_prompt_with_turn(
                    &String::from(target.session_id),
                    text.as_str(),
                    effort.as_deref(),
                )
                .await;
            match outcome {
                ManagedPromptOutcome::Completed(text) => NativeAnswer::Completed { text, turn },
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

pub(super) struct SessionLogRemoteReplyPort(
    pub(super) std::sync::Arc<switchboard_session_events::SessionLogWriter>,
);
impl RemoteReplyLogPort for SessionLogRemoteReplyPort {
    fn locate<'a>(
        &'a self,
        target: &'a SessionRef,
        input: &'a str,
    ) -> RuntimeFuture<'a, Option<(uuid::Uuid, String)>> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target).ok()?;
            if String::from(target.endpoint.endpoint_id.clone()) == "codex-local" {
                let head = self
                    .0
                    .saved_head(&switchboard_session_events::session_log_key(&board))
                    .await
                    .ok()??;
                return Some((head.history_id.as_str().parse().ok()?, input.to_owned()));
            }
            let (history, turn) = self
                .0
                .turn_for_input(&switchboard_session_events::session_log_key(&board), input)
                .await
                .ok()??;
            Some((history.as_str().parse().ok()?, turn.as_str().to_owned()))
        })
    }
    fn read<'a>(
        &'a self,
        target: &'a SessionRef,
        history: uuid::Uuid,
        turn: &'a str,
    ) -> RuntimeFuture<'a, Option<String>> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target).ok()?;
            let history =
                switchboard_session_log::SessionLogHistoryId::from_wire(&history.to_string())?;
            self.0
                .turn_assistant_reply_text(
                    &switchboard_session_events::session_log_key(&board),
                    &history,
                    &turn.parse().ok()?,
                )
                .await
                .ok()?
        })
    }
}
