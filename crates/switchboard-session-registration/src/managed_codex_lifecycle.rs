//! A Codex launch remains private until Central registration and local bearer custody agree.
use crate::{
    ProviderSessionRegistration, RegistrationFailure,
    create_admission_policy::{
        admit_authenticated_session_create, check_unproven_create_refusal, validation_failure,
    },
};
use collaboration_protocol::{
    AdapterOperationFailure, ConversationCreateOutcome, ConversationCreateRequest,
    ConversationOperationFailure, ConversationOperationFailureStage, EndpointRef, OperationId,
    ProviderOperationEffect, SessionRef, WorkspaceId,
};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use switchboard_session_store::{
    ProviderRegistrationState, ProviderSessionRecord, ProviderSessionResumeInputs,
};
use tokio_util::sync::CancellationToken;

pub trait ManagedCodexBearerPort: Send + Sync {
    type Pending: Send;
    fn mint_pending(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> std::io::Result<(Self::Pending, PathBuf)>;
    fn settle_for_activation(&self, pending: Self::Pending, target: &SessionRef) -> bool;
    fn ensure_bound_if_missing(&self, target: &SessionRef) -> std::io::Result<()>;
    fn revoke_session(&self, target: &SessionRef);
}

/// The uncommitted launch owns the native connection. Dropping it discards the binding.
pub trait ManagedCodexLaunchPort: Send {
    type Binding: Send;
    fn launch(
        &mut self,
        token_file: PathBuf,
    ) -> impl Future<Output = Result<(SessionRef, Self::Binding), Box<AdapterOperationFailure>>> + Send;
    fn discard(self) -> impl Future<Output = ()> + Send;
    fn activate(
        self,
        binding: Self::Binding,
    ) -> impl Future<Output = Result<ConversationCreateOutcome, Box<AdapterOperationFailure>>> + Send;
}

pub enum ManagedCodexFailure {
    Admission(Box<ConversationOperationFailure>),
    Adapter(Box<AdapterOperationFailure>),
}

pub struct ManagedCodexSessionLifecycle<B> {
    registration: Arc<OnceLock<ProviderSessionRegistration>>,
    bearers: B,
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
        let task = tracker.spawn(async move { self.create(request, authority, launch).await });
        match router_clock::timeout(clock, timeout, task).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) | Err(_) => Ok(ConversationCreateOutcome::Pending { operation_id }),
        }
    }

    async fn create(
        &self,
        request: ConversationCreateRequest,
        authority: Option<(SessionRef, Option<WorkspaceId>)>,
        mut launch: impl ManagedCodexLaunchPort,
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
        let (request, prepared) = registrar
            .prepare_start(admitted)
            .await
            .map_err(|failure| failed(failure, None))?;
        let (pending, token_file) = self
            .bearers
            .mint_pending(request.endpoint.clone(), operation.clone())
            .map_err(|_| failed(RegistrationFailure::Store, None))?;
        let registration =
            prepared.with_record(move |target, updated_at_ms| ProviderSessionRecord {
                target,
                updated_at_ms,
                antigravity_account_id: None,
                working_directory: request.working_directory,
                requested_policy: request.requested_policy,
                created_by: request.created_by,
                approver: request.approver,
                resume: ProviderSessionResumeInputs {
                    requested_mode: Some("auto".to_owned()),
                    ..Default::default()
                },
            });
        registration
            .validate_launch_link()
            .map_err(|failure| failed(failure, None))?;
        let (target, binding) = launch
            .launch(token_file)
            .await
            .map_err(ManagedCodexFailure::Adapter)?;
        if let Err(error) = registration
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
        launch
            .activate(binding)
            .await
            .map_err(ManagedCodexFailure::Adapter)
    }

    pub async fn ensure_bearer_if_registered(
        &self,
        session: &SessionRef,
    ) -> Result<(), RegistrationFailure> {
        let Some(registrar) = self.registration.get() else {
            return Ok(());
        };
        // Serialize the check and publication with local settlement of this record.
        let mut store = registrar.store.lock().await;
        if matches!(
            store
                .provider_registration_state(session)
                .await
                .map_err(|_| RegistrationFailure::Store)?,
            Some(ProviderRegistrationState::Registered { .. })
        ) && !self.stop.is_cancelled()
        {
            self.bearers
                .ensure_bound_if_missing(session)
                .map_err(|_| RegistrationFailure::Store)?;
        }
        Ok(())
    }
}
