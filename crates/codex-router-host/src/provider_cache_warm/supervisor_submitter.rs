//! The real warm-prompt path: the supervisor's prompt admission, refusing a busy session,
//! a prompt fenced by a concurrent policy disable/change, or one authorized for a model
//! the session's owner no longer confirms.
use crate::{
    ExternalProviderSupervisor, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy, session_owner_calls::InputAcceptance,
};
use collaboration_protocol::{OperationId, SessionRef};
use collaboration_runtime::provider_cache_warm::{
    WARM_PROMPT_TEXT, WarmModelFence, WarmPromptFuture, WarmPromptRefused, WarmPromptSubmitter,
    WarmRun,
};
use session_event_model::InputId;
use std::sync::{Arc, Weak};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Holds the supervisor and the operation store weakly: the supervisor owns the
/// runtime whose event sink holds this module, so strong references would be a
/// cycle and would keep the store owned after Host shutdown.
pub(crate) struct SupervisorWarmPromptSubmitter {
    supervisor: Weak<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
}

impl SupervisorWarmPromptSubmitter {
    pub(crate) fn new(
        supervisor: Arc<ExternalProviderSupervisor>,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Self {
        Self {
            supervisor: Arc::downgrade(&supervisor),
            store: Arc::downgrade(&store),
        }
    }
}

impl WarmPromptSubmitter for SupervisorWarmPromptSubmitter {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        Box::pin(async move {
            if fence.is_cancelled() {
                return Err(WarmPromptRefused);
            }
            let (Some(supervisor), Some(store)) = (self.supervisor.upgrade(), self.store.upgrade())
            else {
                return Err(WarmPromptRefused);
            };
            let record = tokio::select! {
                biased;
                () = fence.cancelled() => return Err(WarmPromptRefused),
                loaded = async { store.lock().await.session_record(&target).await } => match loaded {
                    Ok(Some(record)) => record,
                    Ok(None) | Err(_) => return Err(WarmPromptRefused),
                },
            };
            // Re-check the policy fence right before handing the prompt to the provider owner
            // so a disable acknowledged during the store await never submits a warm prompt.
            if fence.is_cancelled() {
                return Err(WarmPromptRefused);
            }
            let content = session_event_model::PromptContent::text(WARM_PROMPT_TEXT.to_owned())
                .map_err(|_| WarmPromptRefused)?;
            let request = ProviderPromptContentsRequest {
                operation_id: OperationId::generate(),
                input_id,
                target,
                requested_by: record.created_by,
                approver: record.approver,
                input: session_event_model::ProviderTurnInput::Prompt(
                    session_event_model::ProviderSubmission::plain(vec![content]),
                ),
                busy: PromptBusyPolicy::RefuseBusy,
            };
            if fence.is_cancelled() {
                return Err(WarmPromptRefused);
            }
            match supervisor
                .submit_warm_owner_prompt(request, run, fence, model)
                .await
            {
                Ok(InputAcceptance::Started) => Ok(()),
                _ => Err(WarmPromptRefused),
            }
        })
    }
}
