//! Durable provider resume, close and reopen operations.

use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationSubmission, ExternalProviderSupervisor, OperationId, PreparedOperation,
    ProviderConversationFuture, ProviderIdentity, ProviderOperationCompletion,
    ProviderOperationEffect, ProviderOperationKind, SessionRef, admitted_submission,
    existing_submission, failure, provider_session_record, unavailable_failure,
};
use collaboration_protocol::{
    CodexGeneration, ConversationCloseRequest, ConversationReopenRequest,
    ConversationResumeRequest, ProviderBindingIdentity,
};
use provider_session_machines::session_lifecycle_machine::{RestoreVia, SessionLifecycle};
use session_event_model::SessionState;
use switchboard_session_store_contracts::{ProviderRegistrationState, SessionDesiredState};

pub(crate) fn resume(
    supervisor: &ExternalProviderSupervisor,
    request: ConversationResumeRequest,
) -> ProviderConversationFuture<'_, ConversationOperationSubmission> {
    let operation_id = request.operation_id.clone();
    let failure_target = Some(request.target.clone());
    let deadline = supervisor.admission_deadline();
    let backend = supervisor.clone();
    supervisor.retain_operation(operation_id, failure_target, async move {
        let target = request.target.clone();
        if let Some(existing) = backend
            .replay_before_dispatch(
                deadline,
                &request.operation_id,
                ProviderOperationKind::ConversationResume,
                &target,
            )
            .await?
        {
            return Ok(existing);
        }
        let before = backend.live_owner(&target);
        backend
            .inner
            .store
            .wait_for_account(&target)
            .await
            .map_err(|_| {
                super::unavailable_failure(request.operation_id.clone(), Some(target.clone()))
            })?;
        let turn = match backend.free_session_load_turn(&target, before) {
            Ok(turn) => turn,
            Err(running) => {
                return backend
                    .join_load(running, request.operation_id, target, RestoreVia::Resume)
                    .await;
            }
        };
        let (lease, load_ticket) = backend.fence_load(&target, &request.operation_id).await?;
        let deadline = backend.admission_deadline();
        let (binding, runtime) = backend.runtime_binding(
            &target.endpoint,
            &request.operation_id,
            Some(target.clone()),
        )?;
        let observed = backend.observed_capabilities(&target);
        if !backend
            .within_admission(
                deadline,
                &request.operation_id,
                Some(&target),
                runtime.connection.capabilities(observed),
            )
            .await?
            .resume
        {
            return Err(failure(
                ConversationOperationFailureKind::UnsupportedCapability,
                ConversationOperationFailureStage::Binding,
                ProviderOperationEffect::None,
                "provider runtime does not advertise conversation resume",
                request.operation_id,
                Some(target),
            ));
        }
        let prepared = backend
            .prepare_operation(
                deadline,
                request.operation_id.clone(),
                ProviderOperationKind::ConversationResume,
                binding,
                Some(&target),
            )
            .await?;
        match prepared {
            PreparedOperation::Existing(operation) => Ok(existing_submission(operation)),
            PreparedOperation::Admitted { snapshot, live } => {
                *live
                    .lease
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = lease;
                let operation_id = request.operation_id.clone();
                let record = Box::new(provider_session_record(
                    backend.inner.pin(&target),
                    target,
                    request.working_directory,
                    request.requested_policy,
                    request.requested_by,
                    request.approver,
                    switchboard_session_store_contracts::ProviderSessionResumeInputs::default(),
                    backend.inner.now_ms(),
                ));
                let completion_backend = backend.clone();
                backend.spawn_operation_for_handoff(operation_id.clone(), live, async move {
                    let ended = super::provider_owner_operations::restore(
                        &completion_backend,
                        operation_id,
                        record,
                        RestoreVia::Resume,
                        load_ticket,
                    )
                    .await;
                    turn.end(super::session_load_turns::end_of(&ended));
                    ended
                });
                Ok(admitted_submission(snapshot))
            }
        }
    })
}

#[derive(Clone, Copy)]
enum SavedChange {
    Close,
    Reopen,
}

impl SavedChange {
    fn operation_kind(self) -> ProviderOperationKind {
        match self {
            Self::Close => ProviderOperationKind::ConversationClose,
            Self::Reopen => ProviderOperationKind::ConversationReopen,
        }
    }
}

impl ExternalProviderSupervisor {
    /// Release the provider run without changing the saved session's desired state.
    pub async fn close_for_account_switch(
        &self,
        target: SessionRef,
        operation: OperationId,
    ) -> bool {
        let _turn = self.session_load_turn(&target).await;
        let door = self.session_door(&target);
        if !self.sleeping(&target)
            && !matches!(
                super::provider_owner_operations::close(self, operation, target.clone(), true)
                    .await,
                ProviderOperationCompletion::Owned {
                    result: Ok(ConversationOperationSettlement::Closed {
                        router_closed: false,
                        ..
                    }),
                    ..
                }
            )
        {
            return false;
        }
        match door {
            Some(door) => door.evict_for_account_switch(&target).await.is_ok(),
            None => true,
        }
    }

    /// An attached binding only. Looking up an asleep session must never launch it.
    pub fn live_binding(&self, target: &SessionRef) -> Option<ProviderBindingIdentity> {
        self.inner
            .for_session(target)
            .filter(|runtime| !runtime.retirement.is_cancelled())
            // Native Codex shares its endpoint with legacy helpers. Only a live
            // owner can take close/reopen away from saved-session control.
            .filter(|runtime| {
                runtime.identity.runtime.provider != collaboration_protocol::ProviderKind::Codex
                    || self
                        .has_live_owner(&target.endpoint, &String::from(target.session_id.clone()))
            })
            .map(|runtime| runtime.identity.clone())
    }

    /// The Host supplies the authenticated registrar. It runs inside the
    /// operation's custody, after deduplication and before any harness effect.
    pub fn close_with_authority<F>(
        &self,
        request: ConversationCloseRequest,
        save: impl FnOnce(SessionRef, ProviderIdentity) -> F + Send + 'static,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission>
    where
        F: Future<Output = Result<(), ConversationOperationFailure>> + Send + 'static,
    {
        let target = request.target;
        self.submit_saved_change(
            request.operation_id,
            request.generation,
            target.clone(),
            SavedChange::Close,
            async move { save(target, request.requested_by).await },
        )
    }

    pub fn reopen_with_authority<F>(
        &self,
        request: ConversationReopenRequest,
        save: impl FnOnce(SessionRef, ProviderIdentity) -> F + Send + 'static,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission>
    where
        F: Future<Output = Result<(), ConversationOperationFailure>> + Send + 'static,
    {
        let target = request.target;
        self.submit_saved_change(
            request.operation_id,
            request.generation,
            target.clone(),
            SavedChange::Reopen,
            async move { save(target, request.requested_by).await },
        )
    }

    pub(super) fn close_legacy(
        &self,
        request: ConversationCloseRequest,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        self.submit_legacy_change(
            request.operation_id,
            request.generation,
            request.target,
            SavedChange::Close,
        )
    }

    pub fn reopen(
        &self,
        request: ConversationReopenRequest,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        self.submit_legacy_change(
            request.operation_id,
            request.generation,
            request.target,
            SavedChange::Reopen,
        )
    }

    fn submit_legacy_change(
        &self,
        operation: OperationId,
        generation: Option<CodexGeneration>,
        target: SessionRef,
        change: SavedChange,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        let backend = self.clone();
        self.submit_saved_change(
            operation.clone(),
            generation,
            target.clone(),
            change,
            async move {
                let refused = || unavailable_failure(operation.clone(), Some(target.clone()));
                if !cfg!(any(test, feature = "test-support"))
                    || backend.inner.authority.registration_required()
                {
                    return Err(refused());
                }
                let mut store = backend.inner.store.lock().await;
                if !matches!(
                    store.provider_registration_state(&target).await,
                    Ok(Some(ProviderRegistrationState::Legacy))
                ) {
                    return Err(refused());
                }
                let now = backend.inner.now_ms();
                let current = store
                    .session_record(&target)
                    .await
                    .map_err(|_| refused())?
                    .ok_or_else(refused)?;
                if matches!(
                    (change, current.desired_state),
                    (SavedChange::Close, SessionDesiredState::Closed { .. })
                        | (SavedChange::Reopen, SessionDesiredState::Open)
                ) {
                    return Ok(());
                }
                let desired = match change {
                    SavedChange::Close => SessionDesiredState::Closed { closed_at_ms: now },
                    SavedChange::Reopen => SessionDesiredState::Open,
                };
                if !store
                    .set_session_desired_state(&target, desired, now)
                    .await
                    .map_err(|_| refused())?
                {
                    return Err(refused());
                }
                Ok(())
            },
        )
    }

    fn submit_saved_change(
        &self,
        operation: OperationId,
        generation: Option<CodexGeneration>,
        target: SessionRef,
        change: SavedChange,
        save: impl Future<Output = Result<(), ConversationOperationFailure>> + Send + 'static,
    ) -> ProviderConversationFuture<'static, ConversationOperationSubmission> {
        let backend = self.clone();
        let deadline = self.admission_deadline();
        self.retain_operation(operation.clone(), Some(target.clone()), async move {
            if let Some(existing) = backend
                .replay_before_dispatch(deadline, &operation, change.operation_kind(), &target)
                .await?
            {
                return Ok(existing);
            }
            let binding = backend.live_binding(&target);
            if generation.as_ref().is_some_and(|expected| {
                binding
                    .as_ref()
                    .is_none_or(|current| &current.generation != expected)
            }) {
                return Err(failure(
                    ConversationOperationFailureKind::StaleGeneration,
                    ConversationOperationFailureStage::Binding,
                    ProviderOperationEffect::None,
                    "the provider binding changed",
                    operation,
                    Some(target),
                ));
            }
            let Some(binding) = binding else {
                return Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Binding,
                    ProviderOperationEffect::None,
                    "external provider binding is retired",
                    operation,
                    Some(target),
                ));
            };
            // A single provider binding can serve any session ID. Resolve the exact
            // saved target after replay, before creating a durable operation.
            if backend.inner.authority.registration_required() {
                backend
                    .within_admission(
                        deadline,
                        &operation,
                        Some(&target),
                        backend
                            .inner
                            .authority
                            .check_session_control_target(&operation, &target),
                    )
                    .await??;
            }
            let prepared = backend
                .prepare_operation(
                    deadline,
                    operation.clone(),
                    change.operation_kind(),
                    binding,
                    Some(&target),
                )
                .await?;
            match prepared {
                PreparedOperation::Existing(operation) => Ok(existing_submission(operation)),
                PreparedOperation::Admitted { snapshot, live } => {
                    let owner = backend.clone();
                    backend.spawn_operation_for_handoff(operation.clone(), live, async move {
                        if let Err(refusal) = save.await {
                            return ProviderOperationCompletion::Failure(refusal);
                        }
                        if matches!(change, SavedChange::Close) {
                            owner.inner.prompts_before_load.end_for_close(&target);
                        }
                        owner.confirm_saved_change(&target);
                        match change {
                            SavedChange::Close => {
                                owner.release_after_close(operation, target).await
                            }
                            SavedChange::Reopen => {
                                if owner.sleeping(&target) {
                                    owner.publish_mirror(&target, SessionState::Unloaded).await;
                                }
                                ProviderOperationCompletion::Success {
                                    settlement: ConversationOperationSettlement::Reopened {
                                        target: target.clone(),
                                    },
                                    target: Some(target),
                                    session_record: None,
                                }
                            }
                        }
                    });
                    Ok(admitted_submission(snapshot))
                }
            }
        })
    }

    fn sleeping(&self, target: &SessionRef) -> bool {
        self.owner_session_snapshot(target)
            .is_none_or(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. }))
    }

    fn confirm_saved_change(&self, target: &SessionRef) {
        let cell = self.inner.uncertainty.slot(&target.endpoint);
        if let Some(outcomes) = cell.outcomes.get() {
            crate::binding_dispatch_permit::lock(outcomes).saved_state_confirmed(target);
            cell.eligibility_changed();
        }
    }

    async fn publish_mirror(&self, target: &SessionRef, state: SessionState) {
        if let Err(error) = self
            .inner
            .owner_hub
            .publish_saved_state(target, state)
            .await
        {
            tracing::warn!(?error, "could not publish saved provider state");
        }
    }

    async fn release_after_close(
        &self,
        operation: OperationId,
        target: SessionRef,
    ) -> ProviderOperationCompletion {
        if self.sleeping(&target) {
            self.publish_mirror(&target, SessionState::Closed).await;
            return super::provider_owner_operations::closed_without_harness(target);
        }
        // A failed capabilities probe never vetoes a committed close.
        // The owner can still interrupt and release the run locally.
        let supports_close = router_clock::timeout_at(
            self.inner.clock.as_ref(),
            self.admission_deadline(),
            self.session_capabilities(&target),
        )
        .await
        .ok()
        .flatten()
        .is_some_and(|report| report.close);
        let completion = super::provider_owner_operations::close(
            self,
            operation,
            target.clone(),
            supports_close,
        )
        .await;
        self.publish_mirror(&target, SessionState::Closed).await;
        completion
    }

    /// An explicit reopen observed during link recovery restores the replay
    /// boundary even if this process did not receive the original reply.
    pub fn reopen_callback(
        &self,
    ) -> impl Fn(SessionRef) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync + use<>
    {
        let weak = std::sync::Arc::downgrade(&self.inner);
        move |target| {
            let inner = weak.upgrade();
            Box::pin(async move {
                let Some(inner) = inner else { return };
                let backend = ExternalProviderSupervisor { inner };
                backend.confirm_saved_change(&target);
                if backend.sleeping(&target) {
                    backend
                        .publish_mirror(&target, SessionState::Unloaded)
                        .await;
                }
            })
        }
    }

    /// Reconciliation already saved Central's decision. This release keeps
    /// the credential and history intact for an explicit Reopen.
    pub fn reversible_close_callback(
        &self,
    ) -> impl Fn(SessionRef) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync + use<>
    {
        let weak = std::sync::Arc::downgrade(&self.inner);
        move |target| {
            let inner = weak.upgrade();
            Box::pin(async move {
                let Some(inner) = inner else {
                    return;
                };
                let backend = ExternalProviderSupervisor { inner };
                backend.inner.prompts_before_load.end_for_close(&target);
                backend.confirm_saved_change(&target);
                if backend.sleeping(&target) {
                    backend.publish_mirror(&target, SessionState::Closed).await;
                    return;
                }
                let operation = OperationId::generate();
                let store = backend.inner.store.clone();
                let check_target = target.clone();
                let check_operation = operation.clone();
                let close = backend
                    .submit_saved_change(operation, None, target, SavedChange::Close, async move {
                        match store.lock().await.session_record(&check_target).await {
                            Ok(Some(record))
                                if matches!(
                                    record.desired_state,
                                    SessionDesiredState::Closed { .. }
                                ) =>
                            {
                                Ok(())
                            }
                            _ => Err(unavailable_failure(check_operation, Some(check_target))),
                        }
                    })
                    .await;
                if let Err(error) = close {
                    tracing::warn!(kind = ?error.kind, "could not admit recovered provider close");
                }
            })
        }
    }
}
