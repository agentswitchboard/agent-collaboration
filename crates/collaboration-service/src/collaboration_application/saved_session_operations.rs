//! Durable lifecycle submissions also work before a harness has a live binding.
use super::{
    ConversationFailure, ConversationOperations, LocalFailure, local_failure, operation_snapshot,
};
use collaboration_contracts::AuthenticatedSessionCreator;
use collaboration_contracts::ProviderConversationFuture;
use collaboration_protocol::remote_sessions::{
    ListWorkspaceSessionsReply, RemoteControlResult, RemotePromptInput, RemotePromptResult,
    RemoteSessionAction, RemoteSessionError, WorkspaceSessionsInput,
};
use collaboration_protocol::{
    CodexGeneration, ConversationAdmissionState, ConversationBindingIdentity,
    ConversationCloseRequest, ConversationOperationFailureKind, ConversationOperationSettlement,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitResult,
    ConversationOutputUnavailableReason, ConversationReopenRequest, NonEmptyText, OperationId,
    ProviderIdentity, ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
    ProviderReconciliationState, SessionRef,
};
use std::sync::Arc;
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult,
};
use tokio_util::task::TaskTracker;

pub type SavedProviderClose =
    dyn Fn(SessionRef) -> futures_util::future::BoxFuture<'static, ()> + Send + Sync;

#[derive(Clone, Copy)]
pub enum SavedSessionChange {
    Close,
    Reopen,
}
impl SavedSessionChange {
    /// Both callers run this entire sequence in a tracked task. Losing the
    /// caller cannot interrupt the local mirror after Central has accepted.
    pub async fn save_and_publish<SaveError>(
        self,
        target: &SessionRef,
        save: impl Future<Output = Result<(), SaveError>>,
        release_codex: impl FnOnce(&SessionRef),
        close_provider: Option<&SavedProviderClose>,
        hub: Option<&switchboard_session_events::ProviderSessionEventHub>,
    ) -> Result<(), SaveError> {
        use session_event_model::SessionState;
        save.await?;
        let state = match self {
            Self::Close => {
                release_codex(target);
                // A worker could have loaded during the save. The reconciliation
                // callback rechecks the binding and owns publication after release.
                if let Some(close) = close_provider {
                    close(target.clone()).await;
                    return Ok(());
                }
                SessionState::Closed
            }
            Self::Reopen => SessionState::Unloaded,
        };
        if let Some(hub) = hub
            && let Err(error) = hub.publish_saved_state(target, state).await
        {
            tracing::warn!(?error, "saved session state publication failed");
        }
        Ok(())
    }

    #[must_use]
    pub fn kind(self) -> ProviderOperationKind {
        match self {
            Self::Close => ProviderOperationKind::ConversationClose,
            Self::Reopen => ProviderOperationKind::ConversationReopen,
        }
    }
}

/// The Host supplies the authenticated registration owner and target-scoped teardown.
pub trait SavedSessionControlPort: Send + Sync {
    /// A native-only Host has registration even when no external provider runs.
    fn remote_start(
        &self,
        _request: collaboration_protocol::ConversationCreateRequest,
        _creator: AuthenticatedSessionCreator,
        _workspace: Option<collaboration_protocol::WorkspaceId>,
        _timeout: std::time::Duration,
    ) -> Option<ProviderConversationFuture<'_, collaboration_protocol::ConversationCreateOutcome>>
    {
        None
    }

    fn workspace_sessions_list(
        &self,
        _caller: AuthenticatedSessionCreator,
        _input: WorkspaceSessionsInput,
    ) -> futures_util::future::BoxFuture<'_, Result<ListWorkspaceSessionsReply, RemoteSessionError>>
    {
        Box::pin(std::future::ready(Err(RemoteSessionError::Unavailable)))
    }
    fn control_remote_session(
        &self,
        _caller: AuthenticatedSessionCreator,
        _target: workspace_ids::SessionRef,
        _action: RemoteSessionAction,
    ) -> futures_util::future::BoxFuture<'_, Result<RemoteControlResult, RemoteSessionError>> {
        Box::pin(std::future::ready(Err(RemoteSessionError::Unavailable)))
    }
    fn prompt_remote_session(
        &self,
        _caller: AuthenticatedSessionCreator,
        _input: RemotePromptInput,
        _timeout: std::time::Duration,
    ) -> futures_util::future::BoxFuture<'_, Result<RemotePromptResult, RemoteSessionError>> {
        Box::pin(std::future::ready(Err(RemoteSessionError::Unavailable)))
    }
    fn require_open<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Result<(), ConversationOperationFailureKind>>;
    fn codex_binding(&self, target: &SessionRef) -> Option<(CodexGeneration, NonEmptyText)>;
    fn release(&self, target: &SessionRef);
    fn change(
        &self,
        change: SavedSessionChange,
        operation: OperationId,
        target: SessionRef,
        actor: ProviderIdentity,
    ) -> ProviderConversationFuture<'_, ()>;
}

#[derive(Clone)]
pub struct SavedSessionControl {
    pub port: Arc<dyn SavedSessionControlPort>,
    pub close_provider: Option<Arc<SavedProviderClose>>,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
    pub tasks: TaskTracker,
    pub hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
}

impl ConversationOperations {
    /// Agent tools carry no private lease. Their target must be a public session.
    pub async fn public_session_target(&self, target: &SessionRef) -> bool {
        let Some(store) = &self.provider_operations else {
            return true;
        };
        match store.lock().await.side_session(target).await {
            Ok(None) => true,
            Ok(Some(side)) => matches!(
                side.lifetime,
                switchboard_session_store::side_session_records::LeaseLifetime::Kept
            ),
            Err(_) => false,
        }
    }

    /// Match a reminder to the registered parent, including a parent named by Central ID.
    pub async fn is_delegate_of(&self, target: &SessionRef, caller: &SessionRef) -> bool {
        use switchboard_session_store::StoredDelegateParent;
        use switchboard_session_store_contracts::ProviderRegistrationState;
        let Some(store) = &self.provider_operations else {
            return false;
        };
        let mut store = store.lock().await;
        match store.delegate_parent(target).await {
            Ok(Some(StoredDelegateParent::LocalSession(parent))) => parent == *caller,
            Ok(Some(StoredDelegateParent::RemoteCentralSession(parent))) => {
                matches!(store.managed_session_read_denied(caller).await, Ok(false))
                    && matches!(
                        store.provider_registration_state(caller).await,
                        Ok(Some(ProviderRegistrationState::Registered { binding, .. }))
                            if binding.central_session_id == parent
                    )
            }
            Ok(Some(StoredDelegateParent::Human { .. }) | None) | Err(_) => false,
        }
    }
    pub async fn workspace_sessions_list(
        &self,
        caller: AuthenticatedSessionCreator,
        input: WorkspaceSessionsInput,
    ) -> Result<ListWorkspaceSessionsReply, RemoteSessionError> {
        self.saved_control
            .as_ref()
            .ok_or(RemoteSessionError::Unavailable)?
            .port
            .workspace_sessions_list(caller, input)
            .await
    }
    pub async fn control_remote_session(
        &self,
        caller: AuthenticatedSessionCreator,
        target: workspace_ids::SessionRef,
        action: RemoteSessionAction,
    ) -> Result<RemoteControlResult, RemoteSessionError> {
        self.saved_control
            .as_ref()
            .ok_or(RemoteSessionError::Unavailable)?
            .port
            .control_remote_session(caller, target, action)
            .await
    }
    pub async fn prompt_remote_session(
        &self,
        caller: AuthenticatedSessionCreator,
        input: RemotePromptInput,
        timeout: std::time::Duration,
    ) -> Result<RemotePromptResult, RemoteSessionError> {
        self.saved_control
            .as_ref()
            .ok_or(RemoteSessionError::Unavailable)?
            .port
            .prompt_remote_session(caller, input, timeout)
            .await
    }
    #[must_use]
    pub fn with_saved_session_control(mut self, control: SavedSessionControl) -> Self {
        self.saved_control = Some(control);
        self
    }

    /// A previously submitted operation may still report its saved answer. The
    /// submission owner checks its exact identity again before any dispatch.
    pub async fn guard_session_work(
        &self,
        target: &SessionRef,
        caller: Option<&SessionRef>,
        operation_id: Option<&OperationId>,
        kind: ProviderOperationKind,
    ) -> Result<(), ConversationOperationFailureKind> {
        let Some(control) = &self.saved_control else {
            return Ok(());
        };
        if let (Some(store), Some(id)) = (&self.provider_operations, operation_id)
            && let Some(record) = store
                .lock()
                .await
                .inspect(id)
                .await
                .map_err(|_| ConversationOperationFailureKind::Unavailable)?
            && record.operation_kind == kind
            && record.target.as_ref() == Some(target)
        {
            return Ok(());
        }
        if let Some(actor) = caller {
            control.port.require_open(actor).await?;
        }
        control.port.require_open(target).await
    }

    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn conversation_close(
        &self,
        request: ConversationCloseRequest,
    ) -> Result<ConversationOperationSubmission, ConversationFailure> {
        self.control_session(
            SavedSessionChange::Close,
            request.operation_id,
            request.target,
            request.generation,
            request.requested_by,
            request.approver,
        )
        .await
    }

    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    pub async fn conversation_reopen(
        &self,
        request: ConversationReopenRequest,
    ) -> Result<ConversationOperationSubmission, ConversationFailure> {
        self.control_session(
            SavedSessionChange::Reopen,
            request.operation_id,
            request.target,
            request.generation,
            request.requested_by,
            request.approver,
        )
        .await
    }

    #[expect(clippy::result_large_err, reason = "Preserve typed failure payloads.")]
    async fn control_session(
        &self,
        change: SavedSessionChange,
        operation_id: OperationId,
        target: SessionRef,
        expected: Option<CodexGeneration>,
        requested_by: ProviderIdentity,
        approver: ProviderIdentity,
    ) -> Result<ConversationOperationSubmission, ConversationFailure> {
        let reject = |reason| local_failure(reason, operation_id.clone(), Some(target.clone()));
        if target.endpoint.service_id != *self.identity.service_id()
            || !self.actor_is_local(&requested_by)
            || !self.actor_is_local(&approver)
        {
            return Err(reject(LocalFailure::InvalidIdentity));
        }
        let kind = change.kind();
        // Replay precedes binding and state checks, even after a restart.
        let stored = if let Some(store) = &self.provider_operations {
            store
                .lock()
                .await
                .inspect(&operation_id)
                .await
                .map_err(|_| reject(LocalFailure::Unavailable))?
                .map(operation_snapshot)
                .transpose()?
        } else {
            None
        };
        let existing = match (stored, self.backend()) {
            (None, Some(backend)) => backend
                .lookup_existing(operation_id.clone())
                .await
                .map_err(ConversationFailure::Operation)?,
            (stored, _) => stored,
        };
        if let Some(operation) = existing {
            return replay(operation, kind, &target);
        }

        if let Some(backend) = self.backend()
            && matches!(self.provider_unavailability(&target.endpoint), Ok(None))
            && let Some(binding) = backend.live_binding(&target)
        {
            if binding.endpoint != target.endpoint {
                return Err(reject(LocalFailure::InvalidBinding));
            }
            if expected
                .as_ref()
                .is_some_and(|generation| generation != &binding.generation)
            {
                return Err(reject(LocalFailure::StaleGeneration));
            }
            let generation = Some(binding.generation);
            return match change {
                SavedSessionChange::Close => {
                    backend
                        .close(ConversationCloseRequest {
                            operation_id,
                            target,
                            generation,
                            requested_by,
                            approver,
                        })
                        .await
                }
                SavedSessionChange::Reopen => {
                    backend
                        .reopen(ConversationReopenRequest {
                            operation_id,
                            target,
                            generation,
                            requested_by,
                            approver,
                        })
                        .await
                }
            }
            .map_err(ConversationFailure::Operation);
        }
        let endpoint = target.endpoint.clone();
        let binding = match self
            .saved_control
            .as_ref()
            .and_then(|control| control.port.codex_binding(&target))
        {
            Some((generation, listener_path)) => {
                if expected.is_some_and(|value| value != generation) {
                    return Err(reject(LocalFailure::StaleGeneration));
                }
                ConversationBindingIdentity::CodexAcp {
                    endpoint,
                    listener_path,
                    generation,
                }
            }
            None if expected.is_some() => return Err(reject(LocalFailure::StaleGeneration)),
            None => ConversationBindingIdentity::SavedSession { endpoint },
        };
        let control = self
            .saved_control
            .clone()
            .ok_or_else(|| reject(LocalFailure::Unavailable))?;
        let store = self
            .provider_operations
            .clone()
            .ok_or_else(|| reject(LocalFailure::Unavailable))?;
        let tasks = control.tasks.clone();
        let pending = operation_id.clone();
        // A client disconnect cannot drop a mutation between Central and the local mirror.
        tasks
            .spawn(async move {
                let now = control.clock.utc_now().timestamp_millis();
                let admission = ProviderOperationAdmission {
                    operation_id: pending.clone(),
                    operation_kind: kind,
                    binding,
                    admitted_at_ms: now,
                };
                let admitted = store
                    .lock()
                    .await
                    .admit_with_target(admission, Some(&target), Some(now), None, || true)
                    .await
                    .map_err(|_| {
                        local_failure(
                            LocalFailure::Unavailable,
                            pending.clone(),
                            Some(target.clone()),
                        )
                    })?;
                match admitted {
                    Some(ProviderOperationAdmissionResult::Existing(record)) => {
                        return replay(operation_snapshot(record)?, kind, &target);
                    }
                    Some(ProviderOperationAdmissionResult::Admitted(_)) => {}
                    None => {
                        return Err(local_failure(
                            LocalFailure::Unavailable,
                            pending,
                            Some(target),
                        ));
                    }
                }
                let result = change
                    .save_and_publish(
                        &target,
                        control
                            .port
                            .change(change, pending.clone(), target.clone(), requested_by),
                        |target| control.port.release(target),
                        control.close_provider.as_deref(),
                        control.hub.as_deref(),
                    )
                    .await;
                let (effect, reconciliation) = match &result {
                    Ok(()) => (
                        ProviderOperationEffect::Applied,
                        ProviderReconciliationState::Confirmed,
                    ),
                    Err(failure) if failure.effect == ProviderOperationEffect::None => (
                        ProviderOperationEffect::None,
                        ProviderReconciliationState::NotReconcilable,
                    ),
                    Err(_) => (
                        ProviderOperationEffect::Unknown,
                        ProviderReconciliationState::Unresolved,
                    ),
                };
                let record = store
                    .lock()
                    .await
                    .record_terminal(
                        &pending,
                        effect,
                        reconciliation,
                        None,
                        control.clock.utc_now().timestamp_millis(),
                    )
                    .await
                    .map_err(|_| {
                        local_failure(LocalFailure::UncertainControl, pending, Some(target))
                    })?;
                result.map_err(ConversationFailure::Operation)?;
                Ok(ConversationOperationSubmission {
                    admission: ConversationAdmissionState::Admitted,
                    operation: operation_snapshot(record)?,
                })
            })
            .await
            .map_err(|_| local_failure(LocalFailure::UncertainControl, operation_id, None))?
    }
}

#[expect(
    clippy::result_large_err,
    reason = "Preserve typed failures at the application boundary."
)]
fn replay(
    operation: ConversationOperationSnapshot,
    kind: ProviderOperationKind,
    target: &SessionRef,
) -> Result<ConversationOperationSubmission, ConversationFailure> {
    if operation.operation != kind || operation.target.as_ref() != Some(target) {
        return Err(local_failure(
            LocalFailure::ReusedRequestId,
            operation.operation_id,
            Some(target.clone()),
        ));
    }
    Ok(ConversationOperationSubmission {
        admission: ConversationAdmissionState::Existing,
        operation,
    })
}

pub(super) fn control_wait(
    operation: ConversationOperationSnapshot,
) -> ConversationOperationWaitResult {
    let output = match (operation.stage, operation.effect, operation.target.clone()) {
        (ProviderOperationStage::Terminal, ProviderOperationEffect::Applied, Some(target)) => {
            let settlement = if operation.operation == ProviderOperationKind::ConversationClose {
                ConversationOperationSettlement::Closed {
                    target,
                    router_closed: true,
                }
            } else {
                ConversationOperationSettlement::Reopened { target }
            };
            ConversationOperationWaitOutput::Available { settlement }
        }
        (ProviderOperationStage::Terminal, _, _) => {
            ConversationOperationWaitOutput::OutputUnavailable {
                reason: ConversationOutputUnavailableReason::NotRetained,
            }
        }
        _ => ConversationOperationWaitOutput::Pending,
    };
    ConversationOperationWaitResult { operation, output }
}
