//! Mac session registration, custody and recovery over the enrolled work link.

use std::{sync::Arc, time::Duration};

use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    model::SecretStoreError,
    session_secret_sealer::{SessionSecretContext, SessionSecretSealer},
};
use collaboration_protocol::{ConversationCreateRequest, SessionRef};
pub use fleet_identity_protocol::HarnessKind;
use fleet_identity_protocol::SessionCreator;
use router_clock::RuntimeClock;
use switchboard_credentials_store::CredentialsStore;
use switchboard_message_system::{
    CentralWorkPort, CentralWorkRefusal, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionRecord, RecordedAccountProfileId,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

const CALL_BUDGET: Duration = Duration::from_secs(15);
const LIVE_REGISTRATION_RETRY: Duration = Duration::from_millis(100);

mod workspace_operator;
mod workspace_operator_contract;
pub use workspace_operator_contract::*;
mod machine_workspace_read;
mod session_workspace_resolution;
pub use session_workspace_resolution::*;

mod approval_session_record;
#[path = "provider_registration_calls.rs"]
mod calls;
pub mod create_admission_policy;
mod full_access_approval;
mod interactive_session_admission;
mod interactive_session_credentials;
#[path = "provider_live_save_resolution.rs"]
mod live_save_resolution;
mod local_approval_records;
pub mod managed_codex_lifecycle;
mod manual_title_ownership;
mod pending_admission_claimer;
mod pending_admission_queue;
pub use pending_admission_claimer::{
    SessionAdmissionPushWake, run_interactive_admission_reconciler,
};
mod provider_settlement;
mod provider_start_facts;
#[path = "provider_registration_recovery.rs"]
mod recovery;
mod registered_session_scope;
#[cfg(test)]
#[path = "provider_registration_recovery_test_fixture.rs"]
mod registration_fixture;
mod registration_read_scope;
mod registration_state;
mod remote_create_registration;
mod remote_create_submit;
mod remote_prompt_execution;
mod remote_prompt_state;
mod remote_session_caller;
mod remote_session_ops;
pub mod remote_session_runtime;
mod session_approval_status;
mod session_close_recovery;
mod session_close_reopen;
mod session_control_contract;
mod session_control_lanes;
mod session_control_operation;
mod session_control_sync;
mod session_read_directory;
mod session_read_disclosure;
mod session_title_calls;
mod session_title_lanes;
mod session_title_producer;
mod session_title_projection;
mod session_title_settlement;
mod wake_link_refusal;
mod wake_session_proof;

pub use approval_session_record::ApprovalSessionRecord;
pub use full_access_approval::{FullAccessApprovalRefusal, FullAccessRequest};
pub use interactive_session_admission::{
    AdmittedSessionSummary, BearerAdoption, BearerFileRefusal, BearerReloadReport,
    BearerlessCallsEnded, InteractiveAdmission, InteractiveAdmissionInput,
    InteractiveAdmissionOutcome, InteractiveAdmissionRefusal, InteractiveSessionAdmissionService,
    InteractiveSessionBearers, PendingSessionAdmissionSummary,
};
pub use interactive_session_credentials::{
    AdmissionApprovalRefused, AdmittedInteractiveSession, InteractiveAdmissionDisposition,
    InteractiveAdmissionFailure, InteractiveAdmissionRequest, InteractiveAdmissionStep,
    InteractiveHarness, InteractiveSessionCredentials, PendingInteractiveAdmission,
    StoredInteractiveSessions, UnknownInteractiveHarness,
};
use local_approval_records::LocalApprovalRecordCache;
pub use manual_title_ownership::{ManualTitleCheck, ManualTitleCheckError, ManualTitleOwnership};
pub use registered_session_scope::RegisteredSessionScope;
pub use registration_state::RegistrationFailure;
use registration_state::{RegistrationAttempt, StartupReadCustody};
pub use remote_create_registration::{
    LookupRemoteCreateRuntime, RemoteCreateRefusal, RemoteCreateRuntimeTarget,
    RunAdmittedRemoteCreate, remote_create_execution_failed, remote_create_executor,
    remote_create_with_operations,
};
pub use session_approval_status::{
    FullAccessApprovalInput, FullAccessTargetInput, SessionApprovalAction,
    SessionApprovalCallRefusal, SessionApprovalStanding, SessionApprovalSummary,
};
pub use session_control_contract::{
    SessionCloseReopenError, SessionCloseSaved, SessionControlCaller, SessionReopenSaved,
};
pub use session_read_directory::{LiveSessions, RegisteredWorkspace, StoredSessionReadDirectory};
pub use session_read_disclosure::MacApprovalWaitDisclosure;
pub use session_title_calls::TitleUpdateNotAnswered;
pub use session_title_producer::{IgnoredProviderTitle, SessionTitleProducer};
pub use session_title_projection::{
    LocalTitleVersion, PendingTitleUpdate, SessionTitleProjection, TitleProjectionStop,
    TitleUpdateSettlement,
};
pub use session_title_settlement::RouterTitlePublishError;
pub use wake_session_proof::WakeSessionProof;

#[derive(Clone)]
pub struct ProviderSessionRegistration {
    calls: CentralWorkPort,
    custody: KeychainDataKeyCustody,
    store: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    clock: Arc<dyn RuntimeClock>,
    preferences: Option<WorkspacePreferences>,
    read_custody: StartupReadCustody,
    local_records: LocalApprovalRecordCache,
    session_controls: session_control_lanes::SessionControlLanes,
    sync_walk_lock: Arc<Mutex<()>>,
    pub(crate) prompt_waiters: Arc<Mutex<remote_prompt_state::CallerPromptWaiters>>,
    /// Running title lanes; a lane is retired when its registration ends.
    title_lanes: session_title_lanes::TitleLanes,
    #[cfg(any(test, feature = "test-support"))]
    before_initial: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    after_credential_delete: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    before_archive: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    before_close_mirror: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    after_close_save: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    before_end_delivery: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    end_waiting_for_link: tokio::sync::watch::Sender<Option<SessionRef>>,
    #[cfg(any(test, feature = "test-support"))]
    end_calls: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    before_recovery: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    after_scope_install: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    before_forwarder_loop: RegistrationPause,
}

#[cfg(any(test, feature = "test-support"))]
type RegistrationHold = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Default)]
struct RegistrationPause(Arc<std::sync::Mutex<Option<RegistrationHold>>>);

#[cfg(any(test, feature = "test-support"))]
impl RegistrationPause {
    fn hold(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (arrived, wait_for_arrival) = tokio::sync::oneshot::channel();
        let (release, wait_for_release) = tokio::sync::oneshot::channel();
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((arrived, wait_for_release));
        (wait_for_arrival, release)
    }

    async fn reached(&self) {
        let hold = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((arrived, released)) = hold {
            let _notified = arrived.send(());
            let _released = released.await;
        }
    }
}

/// Created only at the trusted post-admission entrance. Public DTOs do not
/// carry this type. Moving it consumes the exact request together with its authority.
pub struct AdmittedProviderStart {
    request: ConversationCreateRequest,
    authority: ProviderStartAuthority,
    link: RegisteredWorkLink,
}

impl AdmittedProviderStart {
    pub fn request(&self) -> &ConversationCreateRequest {
        &self.request
    }

    pub fn operation_id(&self) -> &collaboration_protocol::OperationId {
        &self.request.operation_id
    }
}

pub enum ProviderStartAuthority {
    Operator {
        workspace: OperatorWorkspaceSelection,
    },
    Session {
        session_kind: collaboration_protocol::RequestedSessionKind,
        creator: SessionRef,
        workspace: Option<WorkspaceId>,
    },
    CentralGrant {
        grant: fleet_identity_protocol::SessionCreateGrant,
        workspace: WorkspaceId,
        parent: Option<CentralSessionId>,
        session_creator: Option<CentralSessionId>,
        execution: fleet_identity_protocol::SessionStartExecution,
    },
}

pub enum OperatorWorkspaceSelection {
    Named(WorkspaceId),
    RouterDefault,
}

pub struct ProviderLaunchRegistration {
    fork_profile: Option<uuid::Uuid>,
    registrar: ProviderSessionRegistration,
    link: RegisteredWorkLink,
    attachment: ProviderRegistrationAttachment,
    launch: ProviderRegistrationLaunch,
    record: Box<dyn FnOnce(SessionRef, i64) -> ProviderSessionRecord + Send>,
    creator: SessionCreator,
}

impl ProviderSessionRegistration {
    pub fn new(
        calls: CentralWorkPort,
        custody: KeychainDataKeyCustody,
        store: Arc<Mutex<ProviderOperationStore>>,
        credentials: Arc<Mutex<CredentialsStore>>,
        clock: Arc<dyn RuntimeClock>,
        preferences: Option<WorkspacePreferences>,
    ) -> Self {
        Self {
            calls,
            custody,
            store,
            credentials,
            clock,
            preferences,
            read_custody: StartupReadCustody::default(),
            local_records: LocalApprovalRecordCache::default(),
            session_controls: session_control_lanes::SessionControlLanes::default(),
            sync_walk_lock: Arc::default(),
            prompt_waiters: Arc::default(),
            title_lanes: session_title_lanes::TitleLanes::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_initial: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            after_credential_delete: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_archive: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_close_mirror: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            after_close_save: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_end_delivery: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            end_waiting_for_link: tokio::sync::watch::Sender::new(None),
            #[cfg(any(test, feature = "test-support"))]
            end_calls: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_recovery: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            after_scope_install: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_forwarder_loop: RegistrationPause::default(),
        }
    }

    #[must_use]
    pub fn credentials_store(&self) -> Arc<Mutex<CredentialsStore>> {
        Arc::clone(&self.credentials)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_before_initial_register_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_initial.hold()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_before_recovery_register_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_recovery.hold()
    }

    pub fn registered_link(&self) -> Result<RegisteredWorkLink, CentralWorkRefusal> {
        self.calls.registered_link()
    }

    /// Use the approved full-access approval once at Central for `request`,
    /// executing in `workspace_id` (D119, P1).
    pub async fn consume_full_access(
        &self,
        approval_id: &workspace_ids::SessionApprovalId,
        workspace_id: &workspace_ids::WorkspaceId,
        request: FullAccessRequest<'_>,
    ) -> Result<(), FullAccessApprovalRefusal> {
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        full_access_approval::consume_full_access(
            &self.calls,
            deadline,
            approval_id,
            workspace_id,
            request,
        )
        .await
    }

    /// The interactive-session credentials view over this registrar's own stores.
    fn interactive_sessions(&self) -> InteractiveSessionCredentials {
        InteractiveSessionCredentials::new(
            self.calls.clone(),
            self.custody.clone(),
            Arc::clone(&self.credentials),
            Some(Arc::clone(&self.store)),
            Arc::clone(&self.clock),
        )
    }

    async fn open_binding(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        binding: &ProviderSessionBinding,
    ) -> Result<fleet_identity_protocol::SessionSecret, registration_state::OpenBindingFailure>
    {
        use registration_state::OpenBindingFailure::{Permanent, Transient};
        use switchboard_credentials_store::SessionCredentialStoreError;

        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&binding.central_session_id)
            .await
            .map_err(|error| match error {
                SessionCredentialStoreError::InvalidRecord => {
                    Permanent(RegistrationFailure::Authority)
                }
                _ => Transient(RegistrationFailure::Store),
            })?
            .ok_or(Permanent(RegistrationFailure::Authority))?;
        if !credential_matches_binding(&credential, target, attachment, binding) {
            return Err(Permanent(RegistrationFailure::Authority));
        }
        let context = secret_context(target, attachment, &binding.central_session_id)
            .map_err(|_| Permanent(RegistrationFailure::Authority))?;
        self.unseal_secret(&context, credential.sealed_secret())
            .await
            .map_err(|error| match error {
                SecretStoreError::KeyUnavailable | SecretStoreError::Filesystem { .. } => {
                    Transient(RegistrationFailure::KeyUnavailable)
                }
                _ => Permanent(RegistrationFailure::Authority),
            })
    }

    async fn unseal_secret(
        &self,
        context: &SessionSecretContext,
        sealed_secret: &[u8],
    ) -> Result<fleet_identity_protocol::SessionSecret, SecretStoreError> {
        let sealer = SessionSecretSealer::load(&self.custody).await?;
        let secret = sealer.open(context, sealed_secret)?;
        fleet_identity_protocol::SessionSecret::try_from(secret.expose_secret().to_owned())
            .map_err(|_| SecretStoreError::InvalidCredentialEncoding)
    }

    async fn delete_credential_for(
        &self,
        target: &SessionRef,
        central_session_id: Option<&CentralSessionId>,
    ) {
        let mut credentials = self.credentials.lock().await;
        if let Some(central_id) = central_session_id {
            let _deleted = credentials.delete_session_credential(central_id).await;
        }
        if let Ok(agent_session_id) =
            workspace_ids::SessionId::try_from(String::from(target.session_id.clone()))
        {
            let _deleted = credentials
                .delete_session_credential_by_agent_session_id(&agent_session_id)
                .await;
        }
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    /// `target`'s registration has ended or been settled locally: forget its
    /// local record and retire its title lane.
    fn forget_registration(&self, target: &SessionRef) {
        self.local_records.remove(target);
        self.title_lanes.retire(target);
    }
}

pub struct PreparedRegistration {
    registrar: ProviderSessionRegistration,
    link: RegisteredWorkLink,
    attachment: ProviderRegistrationAttachment,
    launch: ProviderRegistrationLaunch,
    creator: SessionCreator,
}

impl PreparedRegistration {
    /// The workspace this start registers and runs in.
    #[must_use]
    pub fn workspace_id(&self) -> &workspace_ids::WorkspaceId {
        &self.attachment.workspace_id
    }

    pub fn with_record(
        self,
        record: impl FnOnce(SessionRef, i64) -> ProviderSessionRecord + Send + 'static,
    ) -> ProviderLaunchRegistration {
        ProviderLaunchRegistration {
            fork_profile: None,
            registrar: self.registrar,
            link: self.link,
            attachment: self.attachment,
            launch: self.launch,
            creator: self.creator,
            record: Box::new(record),
        }
    }
}

impl ProviderLaunchRegistration {
    /// Store the session with the account it was created on, in the same insert. Nobody ever
    /// sees it without that account.
    #[must_use]
    pub fn pinned_to(self, account: Option<RecordedAccountProfileId>) -> Self {
        let record = self.record;
        Self {
            record: Box::new(move |target, updated_at_ms| ProviderSessionRecord {
                account_profile_id: account,
                ..record(target, updated_at_ms)
            }),
            ..self
        }
    }

    pub fn validate_launch_link(&self) -> Result<(), RegistrationFailure> {
        if self.registrar.registered_link().as_ref().ok() == Some(&self.link) {
            Ok(())
        } else {
            Err(RegistrationFailure::LinkChanged)
        }
    }

    pub async fn register_opening(
        self,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> Result<(), RegistrationFailure> {
        let record = (self.record)(target.clone(), self.registrar.now_ms());
        let mut store = self.registrar.store.lock().await;
        store
            .record_provider_launch(&record, &self.attachment, &self.launch)
            .await
            .map_err(|error| match error {
                switchboard_session_store::ProviderOperationStoreError::SessionIdCollision => {
                    RegistrationFailure::AlreadyRegistered
                }
                _ => RegistrationFailure::Store,
            })?;
        if let Some(profile) = self.fork_profile
            && store
                .pin_account_profile_if_absent(&target, profile)
                .await
                .ok()
                != Some(profile)
        {
            drop(store);
            self.registrar
                .finish_unbound(&target, &self.attachment)
                .await?;
            return Err(RegistrationFailure::Store);
        }
        // A delayed startup scan must never take over a live Initial registration.
        self.registrar.read_custody.note_live_launch(&target);
        drop(store);
        #[cfg(any(test, feature = "test-support"))]
        self.registrar.before_initial.reached().await;
        let registration = self
            .registrar
            .register(
                &self.link,
                &target,
                &self.attachment,
                self.launch,
                self.creator,
                RegistrationAttempt::Initial(stopped),
            )
            .await;
        self.registrar
            .resolve_live_initial(&target, &self.attachment, registration, stopped)
            .await
            .map(|_| ())
    }
}

fn attachment_uses_link(
    attachment: &ProviderRegistrationAttachment,
    link: &RegisteredWorkLink,
) -> bool {
    attachment_uses_enrollment(attachment, link.enrollment())
}

fn attachment_uses_enrollment(
    attachment: &ProviderRegistrationAttachment,
    enrollment: &WorkLinkEnrollment,
) -> bool {
    attachment.machine_id == enrollment.machine_id
        && attachment.organization_id.as_str() == enrollment.organization_id.as_str()
        && attachment.enrollment_id.as_str() == enrollment.enrollment_id.as_str()
}

fn replacement_for(
    attachment: &ProviderRegistrationAttachment,
    current: &RegisteredWorkLink,
) -> bool {
    let enrollment = current.enrollment();
    attachment.machine_id == enrollment.machine_id
        && attachment.organization_id.as_str() == enrollment.organization_id.as_str()
        && attachment.enrollment_id.as_str() != enrollment.enrollment_id.as_str()
}

fn credential_matches_binding(
    credential: &switchboard_credentials_store::StoredSessionCredential,
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
    binding: &ProviderSessionBinding,
) -> bool {
    credential.central_session_id == binding.central_session_id
        && attachment_matches_credential(credential, target, attachment)
}

fn attachment_matches_credential(
    credential: &switchboard_credentials_store::StoredSessionCredential,
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
) -> bool {
    credential.attachment_generation >= 1
        && credential.endpoint_service_id == String::from(target.endpoint.service_id.clone())
        && credential.endpoint_id == String::from(target.endpoint.endpoint_id.clone())
        && credential.machine_id == attachment.machine_id
        && credential.organization_id == attachment.organization_id.as_str()
        && credential.enrollment_id == attachment.enrollment_id.as_str()
        && credential.workspace_id == attachment.workspace_id
        && credential.agent_session_id.as_str() == String::from(target.session_id.clone())
}

fn secret_context(
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
    central_id: &CentralSessionId,
) -> Result<SessionSecretContext, RegistrationFailure> {
    SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        &String::from(target.session_id.clone()),
        central_id.as_str(),
    )
    .map_err(|_| RegistrationFailure::Store)
}
