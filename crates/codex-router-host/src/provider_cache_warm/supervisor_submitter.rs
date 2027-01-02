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
    WARM_PROMPT_TEXT, WarmModelFence, WarmPromptFuture, WarmPromptRefusalReason,
    WarmPromptSubmitter, WarmRun,
};
use session_event_model::InputId;
use std::sync::{Arc, Weak};
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub(crate) type WarmGateSlot = Arc<std::sync::OnceLock<Weak<dyn WarmAccountPinGate>>>;
pub trait WarmAccountPinGate: Send + Sync {
    fn acquire_warm_pin<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<Option<switchboard_account_controller::ReservationGuard>, WarmPromptRefusalReason>,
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
    fn history(&self) -> Option<&dyn collaboration_runtime::provider_cache_warm::WarmHistory> {
        Some(&self.store)
    }
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        previous_pings: u32,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        Box::pin(async move {
            if fence.is_cancelled() {
                return Err(WarmPromptRefusalReason::FenceCancelled);
            }
            let (Some(supervisor), Some(store)) = (self.supervisor.upgrade(), self.store.upgrade())
            else {
                return Err(WarmPromptRefusalReason::SupervisorUnavailable);
            };
            let record = tokio::select! {
                biased;
                () = fence.cancelled() => return Err(WarmPromptRefusalReason::FenceCancelled),
                loaded = async { store.lock().await.session_record(&target).await } => match loaded {
                    Ok(Some(record)) => record,
                    Err(_) => return Err(WarmPromptRefusalReason::Unknown),
                    Ok(None) => return Err(WarmPromptRefusalReason::RecordMissing),
                },
            };
            // Re-check the policy fence right before handing the prompt to the provider owner
            // so a disable acknowledged during the store await never submits a warm prompt.
            if fence.is_cancelled() {
                return Err(WarmPromptRefusalReason::FenceCancelled);
            }
            let _warm_guard = if let Some(gate) = &self.gate {
                let gate = gate
                    .get()
                    .and_then(Weak::upgrade)
                    .ok_or(WarmPromptRefusalReason::PinGateRefused)?;
                tokio::select! {
                    biased;
                    () = fence.cancelled() => return Err(WarmPromptRefusalReason::FenceCancelled),
                    guard = gate.acquire_warm_pin(&target) => guard?,
                }
            } else {
                None
            };
            let content = session_event_model::PromptContent::text(WARM_PROMPT_TEXT.to_owned())
                .map_err(|_| WarmPromptRefusalReason::Unknown)?;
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
                return Err(WarmPromptRefusalReason::FenceCancelled);
            }
            // Once the write starts, await its outcome even when the policy fence closes.
            let mut locked = tokio::select! {
                biased;
                () = fence.cancelled() => return Err(WarmPromptRefusalReason::FenceCancelled),
                locked = store.lock() => locked,
            };
            let submitted = supervisor.clock().utc_now().timestamp_millis();
            let reservation = locked
                .reserve_warm_ping(
                    &request.target,
                    request.input_id.as_str(),
                    submitted,
                    previous_pings,
                )
                .await
                .map_err(|error| match error {
                    ProviderOperationStoreError::NotFound => WarmPromptRefusalReason::RecordMissing,
                    ProviderOperationStoreError::Database(_)
                    | ProviderOperationStoreError::Migration(_)
                    | ProviderOperationStoreError::StorageMaintenance(_)
                    | ProviderOperationStoreError::LegacyCredentialMigration(_)
                    | ProviderOperationStoreError::InvalidIdentity
                    | ProviderOperationStoreError::InvalidRecord
                    | ProviderOperationStoreError::TransitionConflict
                    | ProviderOperationStoreError::SessionIdCollision
                    | ProviderOperationStoreError::SettlementPending => {
                        WarmPromptRefusalReason::Unknown
                    }
                })?;
            drop(locked);
            if fence.is_cancelled() {
                refund_unsent(&store, reservation).await;
                return Err(WarmPromptRefusalReason::FenceCancelled);
            }
            if let Some(notifier) = &self.helper_turn_notifier {
                notifier.register_quiet_input(quiet_input_id.clone());
            }
            let result = supervisor
                .submit_warm_owner_prompt(request, run, fence.clone(), model)
                .await;
            if definitively_unsent(result.as_ref().map_err(|failure| failure.effect)) {
                refund_unsent(&store, reservation).await;
            }
            match result {
                Ok(InputAcceptance::Started) => Ok(()),
                Ok(InputAcceptance::Unknown) => Err(WarmPromptRefusalReason::Unknown),
                other => {
                    if let Some(notifier) = &self.helper_turn_notifier {
                        notifier.forget_quiet_input(quiet_input_id);
                    }
                    Err(
                        if matches!(other, Err(ref failure) if failure.kind == collaboration_protocol::ConversationOperationFailureKind::Busy)
                        {
                            WarmPromptRefusalReason::SessionBusy
                        } else if fence.is_cancelled() {
                            WarmPromptRefusalReason::FenceCancelled
                        } else {
                            WarmPromptRefusalReason::OwnerRefused
                        },
                    )
                }
            }
        })
    }
}

fn definitively_unsent(
    result: Result<&InputAcceptance, collaboration_protocol::ProviderOperationEffect>,
) -> bool {
    matches!(
        result,
        Ok(InputAcceptance::Unsent { .. })
            | Err(collaboration_protocol::ProviderOperationEffect::None)
    )
}

async fn refund_unsent(
    store: &Mutex<ProviderOperationStore>,
    reservation: switchboard_session_store::WarmReservation,
) {
    if let Err(error) = store.lock().await.refund_warm_ping(reservation).await {
        tracing::warn!(%error, "could not refund unsent warm prompt");
    }
}

#[cfg(test)]
#[path = "warm_refusal_test.rs"]
mod refusal_tests;
