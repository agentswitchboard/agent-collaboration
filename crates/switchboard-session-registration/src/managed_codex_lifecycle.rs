//! A Codex launch remains private until Central registration and local bearer custody agree.
use crate::{
    ProviderSessionRegistration, RegistrationFailure,
    create_admission_policy::{
        admit_authenticated_session_create, check_unproven_create_refusal, validation_failure,
    },
    session_close_reopen::{agent_id, refuse_unless_open},
};
use collaboration_protocol::{
    AdapterOperationFailure, ConversationCreateOutcome, ConversationCreateRequest,
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, EndpointRef, OperationId, ProviderOperationEffect,
    ProviderOperationStage, ProviderReconciliationState, SessionRef, WorkspaceId,
};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionRecord, ProviderSessionResumeInputs,
    RecordedAccountProfileId,
};
use tokio_util::sync::CancellationToken;

use collaboration_protocol::{ProviderWorkingDirectory, RouterAccess};

pub struct RegisteredCodexGrant {
    pub access: RouterAccess,
    pub working_directory: ProviderWorkingDirectory,
    pub scratch_folder: Option<ProviderWorkingDirectory>,
}

pub trait ManagedCodexBearerPort: Send + Sync {
    type Pending: Send;
    fn mint_pending(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> std::io::Result<(Self::Pending, PathBuf)>;
    fn settle_for_activation(&self, pending: Self::Pending, target: &SessionRef) -> bool;
    /// The file with the session's credential; `None` for a chat that its owner opened.
    fn ensure_bound_if_missing(&self, target: &SessionRef) -> std::io::Result<Option<PathBuf>>;
    fn revoke_session(&self, target: &SessionRef);
}

/// The supervisor retains recorder cleanup independently of the launch task.
pub type PanicCleanupHandle =
    Arc<dyn Fn(OperationId) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// The uncommitted launch owns the native connection. Dropping it discards the binding.
pub trait ManagedCodexLaunchPort: Send {
    type Binding: Send;
    fn scratch_folder(&self) -> Option<ProviderWorkingDirectory> {
        None
    }
    fn panic_cleanup_handle(&self) -> Option<PanicCleanupHandle> {
        None
    }
    fn launch(
        &mut self,
        token_file: PathBuf,
    ) -> impl Future<Output = Result<(SessionRef, Self::Binding), Box<AdapterOperationFailure>>> + Send;
    /// The account the launched session belongs to. None for the owner's own Codex.
    fn account(&self) -> Option<RecordedAccountProfileId> {
        None
    }
    fn discard(self) -> impl Future<Output = ()> + Send;
    fn activate(
        self,
        binding: Self::Binding,
    ) -> impl Future<Output = Result<ConversationCreateOutcome, Box<AdapterOperationFailure>>> + Send;
}

pub enum ManagedCodexFailure {
    Admission(Box<ConversationOperationFailure>),
    Adapter {
        failure: Box<AdapterOperationFailure>,
        target: Option<SessionRef>,
    },
}

pub struct ManagedCodexSessionLifecycle<B> {
    registration: Arc<OnceLock<ProviderSessionRegistration>>,
    bearers: B,
    in_flight_operations: Arc<Mutex<HashSet<OperationId>>>,
    stop: CancellationToken,
}

impl<B: ManagedCodexBearerPort + 'static> ManagedCodexSessionLifecycle<B> {
    pub fn new(
        registration: Arc<OnceLock<ProviderSessionRegistration>>,
        bearers: B,
        stop: CancellationToken,
    ) -> Self {
        Self {
            registration,
            bearers,
            in_flight_operations: Arc::default(),
            stop,
        }
    }

    pub fn refuse_unproven(&self, operation: OperationId) -> ConversationOperationFailure {
        check_unproven_create_refusal(operation, self.registration.get())
    }

    /// Detaching an API caller must not cancel a dispatch or replay a create operation.
    pub async fn create_tracked(
        self: Arc<Self>,
        request: ConversationCreateRequest,
        authority: Option<(SessionRef, Option<WorkspaceId>)>,
        launch: impl ManagedCodexLaunchPort + 'static,
        tracker: &tokio_util::task::TaskTracker,
        clock: &dyn router_clock::RuntimeClock,
        timeout: std::time::Duration,
    ) -> Result<ConversationCreateOutcome, ManagedCodexFailure> {
        let operation_id = request.operation_id.clone();
        let cleanup = launch.panic_cleanup_handle();
        let supervisor = Arc::clone(&self);
        let operation = operation_id.clone();
        let inner_tracker = tracker.clone();
        let task = tracker.spawn(async move {
            let lifecycle = Arc::clone(&supervisor);
            let inner = inner_tracker.spawn(async move {
                lifecycle.create(request, authority, launch).await
            });
            match inner.await {
                Ok(result) => result,
                Err(error) => {
                    tracing::error!(operation_id = ?operation, %error, "managed Codex create task exited unexpectedly");
                    supervisor.cleanup_panicked_operation(&operation, cleanup.as_ref()).await;
                    Err(unexpected_create_exit(operation))
                }
            }
        });
        match router_clock::timeout(clock, timeout, task).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => {
                tracing::error!(?operation_id, %error, "managed Codex create supervisor exited unexpectedly");
                self.cleanup_panicked_operation(&operation_id, None).await;
                Err(unexpected_create_exit(operation_id))
            }
            Err(_) => Ok(ConversationCreateOutcome::Pending { operation_id }),
        }
    }

    async fn cleanup_panicked_operation(
        &self,
        operation: &OperationId,
        cleanup: Option<&PanicCleanupHandle>,
    ) {
        if let Some(cleanup) = cleanup {
            cleanup(operation.clone()).await;
        }
        let Some(registrar) = self.registration.get() else {
            return;
        };
        let mut store = registrar.store.lock().await;
        let record = match store.inspect(operation).await {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(?operation, %error, "failed to inspect interrupted Codex create");
                return;
            }
        };
        let (effect, reconciliation) = match record.stage {
            ProviderOperationStage::Terminal => return,
            ProviderOperationStage::Admitted => (
                ProviderOperationEffect::None,
                ProviderReconciliationState::NotReconcilable,
            ),
            ProviderOperationStage::MayHaveDispatched => (
                ProviderOperationEffect::Unknown,
                ProviderReconciliationState::Unresolved,
            ),
        };
        if let Err(error) = store
            .record_terminal(operation, effect, reconciliation, None, registrar.now_ms())
            .await
        {
            tracing::error!(?operation, %error, "failed to settle interrupted Codex create");
        }
    }

    async fn create(
        &self,
        request: ConversationCreateRequest,
        authority: Option<(SessionRef, Option<WorkspaceId>)>,
        launch: impl ManagedCodexLaunchPort,
    ) -> Result<ConversationCreateOutcome, ManagedCodexFailure> {
        let operation = request.operation_id.clone();
        let Some((creator, workspace)) = authority else {
            return Err(ManagedCodexFailure::Admission(Box::new(
                self.refuse_unproven(operation),
            )));
        };
        let registrar = self.registration.get();
        let admitted = admit_authenticated_session_create(
            registrar,
            request,
            &creator,
            workspace,
            false,
            "Codex does not support full-access starts",
        )
        .map_err(|failure| ManagedCodexFailure::Admission(Box::new(failure)))?;
        self.create_admitted(admitted, launch).await
    }

    /// Local authority and single-use grants converge before operation admission and bearer minting.
    pub async fn create_admitted(
        &self,
        admitted: crate::AdmittedProviderStart,
        mut launch: impl ManagedCodexLaunchPort,
    ) -> Result<ConversationCreateOutcome, ManagedCodexFailure> {
        let operation = admitted.operation_id().clone();
        let registrar = self.registration.get();
        let failed = |failure: RegistrationFailure, target: Option<SessionRef>| {
            let mut refusal =
                validation_failure(failure.failure_kind(), failure.message(), operation.clone());
            if let Some(target) = target {
                refusal.stage = ConversationOperationFailureStage::Settlement;
                refusal.effect = ProviderOperationEffect::Unknown;
                refusal.target = Some(target);
            }
            ManagedCodexFailure::Admission(Box::new(refusal))
        };
        let registrar = registrar.ok_or_else(|| failed(RegistrationFailure::LinkChanged, None))?;
        // Cover eligibility and minting before the recorder's atomic launch admission.
        let duplicate = || {
            ManagedCodexFailure::Admission(Box::new(validation_failure(
                ConversationOperationFailureKind::InvalidRequest,
                "Codex create operationId already used or in flight",
                operation.clone(),
            )))
        };
        let _guard =
            InFlightOperationGuard::try_acquire(&self.in_flight_operations, operation.clone())
                .ok_or_else(duplicate)?;
        if registrar
            .store
            .lock()
            .await
            .inspect(&operation)
            .await
            .map_err(|_| failed(RegistrationFailure::Store, None))?
            .is_some()
        {
            return Err(duplicate());
        }
        let (request, prepared) = registrar
            .prepare_start(admitted)
            .await
            .map_err(|failure| failed(failure, None))?;
        let (pending, token_file) = self
            .bearers
            .mint_pending(request.endpoint.clone(), operation.clone())
            .map_err(|_| failed(RegistrationFailure::Store, None))?;
        let scratch_folder = launch.scratch_folder();
        let registration =
            prepared.with_record(move |target, updated_at_ms| ProviderSessionRecord {
                account_profile_id: None,
                target,
                updated_at_ms,
                desired_state: Default::default(),
                antigravity_account_id: None,
                working_directory: request.working_directory,
                requested_policy: request.requested_policy,
                created_by: request.created_by,
                approver: request.approver,
                resume: ProviderSessionResumeInputs {
                    requested_mode: Some("auto".to_owned()),
                    scratch_folder,
                    ..Default::default()
                },
            });
        registration
            .validate_launch_link()
            .map_err(|failure| failed(failure, None))?;
        let (target, binding) =
            launch
                .launch(token_file)
                .await
                .map_err(|failure| ManagedCodexFailure::Adapter {
                    failure,
                    target: None,
                })?;
        if let Err(error) = registration
            .pinned_to(launch.account())
            .register_opening(target.clone(), &self.stop)
            .await
        {
            drop(binding);
            drop(pending);
            launch.discard().await;
            return Err(failed(error, Some(target)));
        }
        if self.stop.is_cancelled() || !self.bearers.settle_for_activation(pending, &target) {
            self.bearers.revoke_session(&target);
            launch.discard().await;
            return Err(failed(RegistrationFailure::Store, Some(target)));
        }
        launch.activate(binding).await.map_err(|mut failure| {
            failure.effect = collaboration_protocol::OperationEffect::Unknown;
            self.bearers.revoke_session(&target);
            ManagedCodexFailure::Adapter {
                failure,
                target: Some(target),
            }
        })
    }

    pub async fn require_open_session(
        &self,
        target: &SessionRef,
    ) -> Result<(), crate::SessionCloseReopenError> {
        match self.registration.get() {
            Some(registrar) => registrar.require_open_session(target).await,
            None => Err(crate::SessionCloseReopenError::Unavailable),
        }
    }

    pub async fn registered_codex_grant(
        &self,
        target: &SessionRef,
    ) -> std::io::Result<Option<RegisteredCodexGrant>> {
        let Some(registrar) = self.registration.get() else {
            return Ok(None);
        };
        let record = registrar
            .store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(std::io::Error::other)?;
        Ok(record.map(|record| RegisteredCodexGrant {
            access: record.requested_policy.access,
            working_directory: record.working_directory,
            scratch_folder: record.resume.scratch_folder,
        }))
    }

    /// The file with the credential of a session that the Router started; `None` for every other
    /// chat, open or not. A closed session is refused: it keeps a credential that it has, for a
    /// bridge that runs on, but gets no new one.
    pub async fn ensure_bearer_if_registered(
        &self,
        session: &SessionRef,
    ) -> Result<Option<PathBuf>, crate::SessionCloseReopenError> {
        use crate::SessionCloseReopenError as Failure;
        let Some(registrar) = self.registration.get() else {
            return Ok(None);
        };
        // Serialize the checks and publication with local settlement of this record.
        let mut store = registrar.store.lock().await;
        if matches!(
            store
                .provider_registration_state(session)
                .await
                .map_err(|_| Failure::Unavailable)?,
            Some(ProviderRegistrationState::Registered { .. })
        ) && !self.stop.is_cancelled()
        {
            let state = store
                .session_desired_state_by_id(&agent_id(session)?)
                .await
                .map_err(|_| Failure::Unavailable)?
                .ok_or(Failure::Unavailable)?;
            refuse_unless_open(state)?;
            return self
                .bearers
                .ensure_bound_if_missing(session)
                .map_err(|_| Failure::Unavailable);
        }
        Ok(None)
    }
}

fn unexpected_create_exit(operation: OperationId) -> ManagedCodexFailure {
    let mut failure = validation_failure(
        ConversationOperationFailureKind::OutcomeUnknown,
        "managed Codex create exited unexpectedly; inspect the operation ID before retrying",
        operation,
    );
    failure.stage = ConversationOperationFailureStage::Settlement;
    failure.effect = ProviderOperationEffect::Unknown;
    ManagedCodexFailure::Admission(Box::new(failure))
}

struct InFlightOperationGuard {
    operations: Arc<Mutex<HashSet<OperationId>>>,
    operation: OperationId,
}

impl InFlightOperationGuard {
    fn try_acquire(
        operations: &Arc<Mutex<HashSet<OperationId>>>,
        operation: OperationId,
    ) -> Option<Self> {
        let acquired = operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(operation.clone());
        acquired.then(|| Self {
            operations: Arc::clone(operations),
            operation,
        })
    }
}

impl Drop for InFlightOperationGuard {
    fn drop(&mut self) {
        self.operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.operation);
    }
}

#[cfg(test)]
#[path = "managed_codex_lifecycle_test.rs"]
mod tests;
