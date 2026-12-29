//! A prompt to an open session that is not loaded: the session is loaded first, then the
//! prompt is sent. The prompt is an admitted operation all the while.

use super::{
    ConversationCancelRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationSubmission, ExternalProviderSupervisor, LiveOperation, OperationId,
    PreparedOperation, ProviderOperationCompletion, ProviderOperationEffect, ProviderOperationKind,
    RuntimeBinding, SessionRef, admitted_submission, existing_submission, failure,
    prompts_before_load::{NotSent, PlaceInLine, WaitingPrompt, load_then_hand_over},
    provider_admission_policy::{AdmissionClass, AdmissionMode},
    provider_owner_prompt::OwnerPromptPlacement,
    provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest},
};
use crate::session_owner_calls::InputAcceptance;
use crate::session_store_lane::STORE_WAIT;
use collaboration_protocol::{ConversationOperationQueueState, MessageDelivery};
use futures_util::future::BoxFuture;
use provider_session_machines::{
    prompt_before_load_machine::PromptNotHandedOver, session_lifecycle_machine::SessionLifecycle,
    session_owner::RevokeReason,
};
use std::sync::{Arc, PoisonError};
use tokio::sync::oneshot;

/// Why the session of a prompt could not be loaded. The prompt was not sent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptSessionLoadFailure {
    pub kind: ConversationOperationFailureKind,
    pub reason: String,
}

/// Loads a saved session for a prompt, with the session's own folder and setup.
pub trait PromptSessionLoader: Send + Sync + 'static {
    fn load(&self, target: SessionRef) -> BoxFuture<'static, Result<(), PromptSessionLoadFailure>>;
}

impl ExternalProviderSupervisor {
    /// The loader stays for the life of the Router; a second one is ignored.
    pub fn install_prompt_session_loader(&self, loader: Arc<dyn PromptSessionLoader>) {
        let _already_installed = self.inner.prompt_session_loader.set(loader);
    }

    pub(super) fn session_is_live(&self, target: &SessionRef) -> bool {
        self.owner_session_snapshot(target)
            .is_some_and(|session| matches!(session.lifecycle, SessionLifecycle::Live { .. }))
    }

    /// A steer never loads a session: without a run there is no turn to steer.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn refuse_steer_without_run(
        &self,
        request: &ProviderPromptContentsRequest,
    ) -> Result<(), ConversationOperationFailure> {
        if request.busy != PromptBusyPolicy::Send(MessageDelivery::Steer)
            || self.session_is_live(&request.target)
        {
            return Ok(());
        }
        self.require_registered_target(
            self.admission_deadline(),
            &request.operation_id,
            &request.target,
            ProviderOperationKind::ConversationPrompt,
        )
        .await?;
        Err(failure(
            ConversationOperationFailureKind::NoActiveTurn,
            ConversationOperationFailureStage::Admission,
            ProviderOperationEffect::None,
            "the session is not loaded, so there is no turn to steer; send a prompt, or use auto",
            request.operation_id.clone(),
            Some(request.target.clone()),
        ))
    }

    /// The loader, when this prompt has to wait for a load: its session is not live, or an
    /// earlier prompt still waits for the load.
    pub(super) fn loader_before_prompt(
        &self,
        request: &ProviderPromptContentsRequest,
    ) -> Option<Arc<dyn PromptSessionLoader>> {
        if !matches!(
            request.busy,
            PromptBusyPolicy::Send(MessageDelivery::Auto | MessageDelivery::Queue)
        ) {
            return None;
        }
        let loader = self.inner.prompt_session_loader.get()?;
        (!self.session_is_live(&request.target)
            || self
                .inner
                .prompts_before_load
                .someone_waits(&request.target))
        .then(|| Arc::clone(loader))
    }

    /// Admits the prompt and answers at once; the operation loads the session, then sends.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn place_prompt_after_load(
        &self,
        request: ProviderPromptContentsRequest,
        loader: Arc<dyn PromptSessionLoader>,
    ) -> Result<OwnerPromptPlacement, ConversationOperationFailure> {
        let operation = request.operation_id.clone();
        let target = request.target.clone();
        let binding = self
            .endpoint_identity(&target.endpoint, &operation)?
            .identity
            .clone();
        let place = self.inner.prompts_before_load.join(
            &target,
            operation.clone(),
            request.input_id.clone(),
        );
        let prepared = self
            .admit_operation(
                self.admission_deadline(),
                operation.clone(),
                ProviderOperationKind::ConversationPrompt,
                binding,
                Some(&target),
                AdmissionMode {
                    loads_session: true,
                    ..AdmissionMode::deferred(AdmissionClass::OwnerPlaced)
                },
            )
            .await?;
        let (mut snapshot, live) = match prepared {
            PreparedOperation::Existing(existing) => {
                return Ok(OwnerPromptPlacement {
                    submission: existing_submission(existing),
                    acceptance: None,
                });
            }
            PreparedOperation::Admitted { snapshot, live } => (snapshot, live),
        };
        place.admitted();
        snapshot.queue_state = Some(ConversationOperationQueueState::QUEUED);
        snapshot.input_id = Some(request.input_id.clone());
        let backend = self.clone();
        let waiting = Arc::clone(&live);
        self.spawn_operation(operation.clone(), live, async move {
            match backend
                .load_then_start(request, loader, &waiting, place)
                .await
            {
                Ok((runtime, sign_ins, receipt)) => {
                    backend
                        .started_prompt_end(&runtime, sign_ins, receipt.terminal, operation, target)
                        .await
                }
                Err(failure) => ProviderOperationCompletion::PromptStartFailed {
                    failure,
                    deadline: backend.inner.clock.monotonic_now().after(STORE_WAIT),
                },
            }
        });
        Ok(OwnerPromptPlacement {
            submission: admitted_submission(snapshot),
            acceptance: Some(InputAcceptance::Queued),
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    async fn load_then_start(
        &self,
        request: ProviderPromptContentsRequest,
        loader: Arc<dyn PromptSessionLoader>,
        live: &LiveOperation,
        place: PlaceInLine,
    ) -> Result<
        (
            Arc<RuntimeBinding>,
            Option<u64>,
            crate::session_owner_door::OwnerDeliveryHandle,
        ),
        ConversationOperationFailure,
    > {
        let operation = request.operation_id.clone();
        let target = request.target.clone();
        let load = |place| self.load_open_session(&operation, &target, loader, place);
        let hand_over = |prompt: Arc<WaitingPrompt>| async move {
            let (operation, target) = (request.operation_id.clone(), request.target.clone());
            let lease = self.fence_prompt(&target, &operation).await?;
            *live.lease.lock().unwrap_or_else(PoisonError::into_inner) = lease;
            let (binding, runtime) =
                self.runtime_binding(&target.endpoint, &operation, Some(target.clone()))?;
            let sign_ins = runtime.begin_login_use();
            // Reads again that the session is open: a close can come during the load.
            let receipt = self
                .start_admitted_prompt(request, &binding, &runtime, None, Some(prompt.as_ref()))
                .await?;
            // Whoever waits for the prompt looks at the owner's line from here on.
            live.changed.notify_waiters();
            Ok((runtime, sign_ins, receipt))
        };
        load_then_hand_over(place, load, hand_over)
            .await
            .map_err(|not_sent| {
                let (kind, reason) = match not_sent {
                    NotSent::Failed(failure) => return failure,
                    NotSent::Ended(PromptNotHandedOver::SessionClosed) => (
                        ConversationOperationFailureKind::SessionClosed,
                        RevokeReason::QueueClosed,
                    ),
                    NotSent::Ended(
                        PromptNotHandedOver::Cancelled | PromptNotHandedOver::Refused,
                    ) => (
                        ConversationOperationFailureKind::Unavailable,
                        RevokeReason::Cancelled,
                    ),
                };
                failure(
                    kind,
                    ConversationOperationFailureStage::Dispatch,
                    ProviderOperationEffect::None,
                    reason.human_phrase(),
                    operation.clone(),
                    Some(target.clone()),
                )
            })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    async fn load_open_session(
        &self,
        operation: &OperationId,
        target: &SessionRef,
        loader: Arc<dyn PromptSessionLoader>,
        place: Arc<PlaceInLine>,
    ) -> Result<(), ConversationOperationFailure> {
        if self.session_is_live(target) {
            return Ok(());
        }
        let require_open = || {
            self.require_registered_target(
                self.admission_deadline(),
                operation,
                target,
                ProviderOperationKind::ConversationPrompt,
            )
        };
        require_open().await?;
        // A load is never dropped half way: its program and its account hold it. Until it has
        // ended nobody behind this prompt starts another one.
        let (tell, loaded) = oneshot::channel();
        let load = loader.load(target.clone());
        self.inner.operation_tasks.spawn(async move {
            let _prompt_ended = tell.send(load.await);
            drop(place);
        });
        let Err(refused) = loaded.await.unwrap_or_else(|_| {
            Err(PromptSessionLoadFailure {
                kind: ConversationOperationFailureKind::Unavailable,
                reason: "the load of the session ended without an answer; send the prompt again"
                    .to_owned(),
            })
        }) else {
            return Ok(());
        };
        // A close during the load is the truer reason.
        require_open().await?;
        Err(failure(
            refused.kind,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::None,
            &refused.reason,
            operation.clone(),
            Some(target.clone()),
        ))
    }

    /// The target prompt of a cancel, while its session's owner does not have it.
    pub(super) async fn prompt_before_load(
        &self,
        request: &ConversationCancelRequest,
    ) -> Option<Arc<WaitingPrompt>> {
        let identity = &self.inner.endpoints.get(&request.target.endpoint)?.identity;
        if request.generation.as_ref() != Some(&identity.generation) {
            return None;
        }
        self.inner
            .prompts_before_load
            .before_owner(&request.target, &request.target_operation_id)
            .await
    }

    /// Cancels a prompt that its session's owner does not have yet. When the owner has it by
    /// then, the cancel goes to the owner.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn cancel_prompt_before_load(
        &self,
        request: ConversationCancelRequest,
        prompt: Arc<WaitingPrompt>,
    ) -> Result<ConversationOperationSubmission, ConversationOperationFailure> {
        let binding = self
            .endpoint_identity(&request.target.endpoint, &request.operation_id)?
            .identity
            .clone();
        let prepared = self
            .admit_operation(
                self.admission_deadline(),
                request.operation_id.clone(),
                ProviderOperationKind::ConversationCancel,
                binding,
                Some(&request.target),
                AdmissionMode::canceling(&request.target_operation_id),
            )
            .await?;
        let (snapshot, live) = match prepared {
            PreparedOperation::Existing(existing) => return Ok(existing_submission(existing)),
            PreparedOperation::Admitted { snapshot, live } => (snapshot, live),
        };
        let backend = self.clone();
        let operation = request.operation_id;
        self.spawn_operation_for_handoff(operation.clone(), live, async move {
            if !prompt.cancel().await {
                return super::provider_owner_operations::cancel(
                    &backend,
                    operation,
                    request.target,
                    request.target_operation_id,
                )
                .await;
            }
            ProviderOperationCompletion::Success {
                settlement: ConversationOperationSettlement::CancelRequested {
                    target: request.target.clone(),
                    target_operation_id: request.target_operation_id,
                },
                target: Some(request.target),
                session_record: None,
            }
        });
        Ok(admitted_submission(snapshot))
    }
}
