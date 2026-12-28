//! A prompt to an open session that is not loaded: the session is loaded first, then the
//! prompt is sent. The prompt is an admitted operation all the while.

use super::{
    ConversationCancelRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationSubmission, ExternalProviderSupervisor, LiveOperation, OperationId,
    PreparedOperation, ProviderOperationCompletion, ProviderOperationEffect, ProviderOperationKind,
    RuntimeBinding, SessionRef, admitted_submission, existing_submission, failure,
    provider_admission_policy::{AdmissionClass, AdmissionMode},
    provider_owner_prompt::OwnerPromptPlacement,
    provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest},
};
use crate::session_owner_calls::InputAcceptance;
use crate::session_store_lane::STORE_WAIT;
use collaboration_protocol::{ConversationOperationQueueState, MessageDelivery};
use futures_util::future::BoxFuture;
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_owner::RevokeReason,
};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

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

/// Per session, the prompts that wait for its load, first come first served.
#[derive(Clone, Default)]
pub(crate) struct PromptsBeforeLoad {
    lines: Arc<StdMutex<HashMap<SessionRef, LastPlace>>>,
}

struct LastPlace {
    ticket: u64,
    done: oneshot::Receiver<()>,
}

pub(crate) struct PlaceInLine {
    line: PromptsBeforeLoad,
    target: SessionRef,
    ticket: u64,
    ahead: Option<oneshot::Receiver<()>>,
    /// Dropped with the place: the next prompt's turn.
    _done: oneshot::Sender<()>,
}

impl PromptsBeforeLoad {
    fn lines(&self) -> MutexGuard<'_, HashMap<SessionRef, LastPlace>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn someone_waits(&self, target: &SessionRef) -> bool {
        self.lines().contains_key(target)
    }

    pub(crate) fn join(&self, target: &SessionRef) -> PlaceInLine {
        let (tell, done) = oneshot::channel();
        let mut lines = self.lines();
        let (ticket, ahead) = match lines.entry(target.clone()) {
            Entry::Occupied(mut last) => {
                let ticket = last.get().ticket.wrapping_add(1);
                (ticket, Some(last.insert(LastPlace { ticket, done }).done))
            }
            Entry::Vacant(first) => {
                first.insert(LastPlace { ticket: 0, done });
                (0, None)
            }
        };
        PlaceInLine {
            line: self.clone(),
            target: target.clone(),
            ticket,
            ahead,
            _done: tell,
        }
    }
}

impl PlaceInLine {
    pub(crate) async fn turn(&mut self) {
        if let Some(ahead) = self.ahead.as_mut() {
            let _the_one_ahead_left = ahead.await;
            self.ahead = None;
        }
    }
}

impl Drop for PlaceInLine {
    fn drop(&mut self) {
        let mut lines = self.line.lines();
        if lines
            .get(&self.target)
            .is_some_and(|last| last.ticket == self.ticket)
        {
            lines.remove(&self.target);
        }
    }
}

impl ExternalProviderSupervisor {
    /// The loader stays for the life of the Router; a second one is ignored.
    pub fn install_prompt_session_loader(&self, loader: Arc<dyn PromptSessionLoader>) {
        let _already_installed = self.inner.prompt_session_loader.set(loader);
    }

    fn session_is_live(&self, target: &SessionRef) -> bool {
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
        let cancelled = live.wait_for_session_load();
        let place = self.inner.prompts_before_load.join(&target);
        snapshot.queue_state = Some(ConversationOperationQueueState::RouterQueued);
        snapshot.input_id = Some(request.input_id.clone());
        let backend = self.clone();
        let waiting = Arc::clone(&live);
        self.spawn_operation(operation.clone(), live, async move {
            match backend
                .load_then_start(request, loader, &waiting, place, cancelled)
                .await
            {
                Ok((runtime, receipt)) => {
                    backend
                        .started_prompt_end(&runtime, receipt.terminal, operation, target)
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
        mut place: PlaceInLine,
        cancelled: CancellationToken,
    ) -> Result<
        (
            Arc<RuntimeBinding>,
            crate::session_owner_door::OwnerDeliveryHandle,
        ),
        ConversationOperationFailure,
    > {
        let operation = request.operation_id.clone();
        let target = request.target.clone();
        let loaded = tokio::select! {
            biased;
            () = cancelled.cancelled() => Ok(()),
            loaded = async {
                place.turn().await;
                self.load_open_session(&operation, &target, loader).await
            } => loaded,
        };
        if !live.end_session_load() {
            // Those behind it still wait for the ones ahead of it.
            self.inner
                .operation_tasks
                .spawn(async move { place.turn().await });
            return Err(failure(
                ConversationOperationFailureKind::Unavailable,
                ConversationOperationFailureStage::Dispatch,
                ProviderOperationEffect::None,
                RevokeReason::Cancelled.human_phrase(),
                operation,
                Some(target),
            ));
        }
        loaded?;
        let lease = self.fence_prompt(&target, &operation).await?;
        *live.lease.lock().unwrap_or_else(PoisonError::into_inner) = lease;
        let (binding, runtime) =
            self.runtime_binding(&target.endpoint, &operation, Some(target.clone()))?;
        // Reads again that the session is open: a close can come during the load.
        let receipt = self
            .start_admitted_prompt(request, &binding, &runtime, None)
            .await?;
        drop(place);
        Ok((runtime, receipt))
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
        // A load is never dropped half way: its program and its account hold it.
        let (tell, loaded) = oneshot::channel();
        let load = loader.load(target.clone());
        self.inner.operation_tasks.spawn(async move {
            let _prompt_cancelled = tell.send(load.await);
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

    pub(super) fn waits_for_session_load(&self, operation: &OperationId) -> bool {
        self.inner
            .live_operations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .operations
            .get(operation)
            .is_some_and(|live| live.waits_for_session_load())
    }

    /// The target prompt of a cancel, while it waits for its session's load.
    pub(super) fn prompt_before_load(
        &self,
        request: &ConversationCancelRequest,
    ) -> Option<Arc<LiveOperation>> {
        let identity = &self.inner.endpoints.get(&request.target.endpoint)?.identity;
        self.inner
            .live_operations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .operations
            .get(&request.target_operation_id)
            .filter(|live| {
                live.waits_for_session_load()
                    && live.target().as_ref() == Some(&request.target)
                    && request.generation.as_ref() == Some(&identity.generation)
            })
            .cloned()
    }

    /// Cancels a prompt that waits for its load. When the load ended first the prompt is the
    /// session's, and so is the cancel.
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the operation's typed refusal."
    )]
    pub(super) async fn cancel_prompt_before_load(
        &self,
        request: ConversationCancelRequest,
        prompt: Arc<LiveOperation>,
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
            if !prompt.cancel_session_load() {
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

#[cfg(test)]
#[path = "provider_prompt_session_load_test.rs"]
mod tests;
