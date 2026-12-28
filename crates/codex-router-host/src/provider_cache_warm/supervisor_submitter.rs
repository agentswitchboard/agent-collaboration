//! The real warm-prompt path: the supervisor's prompt admission, refusing a busy session,
//! a prompt fenced by a concurrent policy disable/change, or one authorized for a model
//! the session's owner no longer confirms.
use crate::{
    ExternalProviderSupervisor, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy, session_owner_calls::InputAcceptance,
};
use collaboration_protocol::{OperationId, SessionRef};
use collaboration_runtime::helper_turn_notifier::HelperTurnNotifier;
use collaboration_runtime::provider_cache_warm::{
    WARM_PROMPT_TEXT, WarmModelFence, WarmPromptFuture, WarmPromptRefused, WarmPromptSubmitter,
    WarmRun,
};
use session_event_model::InputId;
use std::sync::{Arc, Weak};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub(crate) type WarmGateSlot = Arc<std::sync::OnceLock<Weak<dyn WarmAccountPinGate>>>;
pub trait WarmAccountPinGate: Send + Sync {
    fn acquire_warm_pin<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<Option<switchboard_account_controller::ReservationGuard>, WarmPromptRefused>,
    >;
}

/// Holds the supervisor and the operation store weakly: the supervisor owns the
/// runtime whose event sink holds this module, so strong references would be a
/// cycle and would keep the store owned after Host shutdown.
pub(crate) struct SupervisorWarmPromptSubmitter {
    gate: Option<WarmGateSlot>,
    helper_turn_notifier: Option<HelperTurnNotifier>,
    supervisor: Weak<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
}

impl SupervisorWarmPromptSubmitter {
    pub(crate) fn with_account_pin_gate(mut self, gate: Option<WarmGateSlot>) -> Self {
        self.gate = gate;
        self
    }

    pub(crate) fn with_helper_turn_notifier(
        mut self,
        notifier: Option<HelperTurnNotifier>,
    ) -> Self {
        self.helper_turn_notifier = notifier;
        self
    }

    pub(crate) fn new(
        supervisor: Arc<ExternalProviderSupervisor>,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Self {
        Self {
            gate: None,
            helper_turn_notifier: None,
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
            let _warm_guard = if let Some(gate) = &self.gate {
                let gate = gate
                    .get()
                    .and_then(Weak::upgrade)
                    .ok_or(WarmPromptRefused)?;
                tokio::select! {
                    biased;
                    ()=fence.cancelled()=>return Err(WarmPromptRefused),
                    guard=gate.acquire_warm_pin(&target)=>guard?,
                }
            } else {
                None
            };
            let content = session_event_model::PromptContent::text(WARM_PROMPT_TEXT.to_owned())
                .map_err(|_| WarmPromptRefused)?;
            let quiet_input_id = input_id.clone();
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
            if let Some(notifier) = &self.helper_turn_notifier {
                notifier.register_quiet_input(quiet_input_id.clone());
            }
            match supervisor
                .submit_warm_owner_prompt(request, run, fence, model)
                .await
            {
                Ok(InputAcceptance::Started) => Ok(()),
                Ok(InputAcceptance::Unknown) => Err(WarmPromptRefused),
                _ => {
                    if let Some(notifier) = &self.helper_turn_notifier {
                        notifier.forget_quiet_input(quiet_input_id);
                    }
                    Err(WarmPromptRefused)
                }
            }
        })
    }
}
