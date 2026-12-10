//! Mac session registration, custody and recovery over the enrolled work link.

use std::{sync::Arc, time::Duration};

use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    model::SecretStoreError,
    session_secret_sealer::{SessionSecretContext, SessionSecretSealer},
};
use collaboration_protocol::{ConversationCreateRequest, ProviderKind, SessionRef};
use fleet_identity_protocol::{
    EndSessionTarget, PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use router_clock::RuntimeClock;
use switchboard_credentials_store::CredentialsStore;
use switchboard_message_system::{
    CentralWorkPort, CentralWorkRefusal, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

const CALL_BUDGET: Duration = Duration::from_secs(15);
const LIVE_REGISTRATION_RETRY: Duration = Duration::from_millis(100);

/// The validated workspace choice read from the Router settings file.
#[derive(Clone, serde::Deserialize)]
#[serde(transparent)]
pub struct DefaultSessionWorkspace(WorkspaceId);

pub struct InvalidDefaultSessionWorkspace;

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
#[path = "provider_registration_recovery.rs"]
mod recovery;
mod registration_state;
mod remote_create_registration;
mod remote_create_submit;
mod session_approval_status;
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
pub use registration_state::RegistrationFailure;
use registration_state::{RegistrationAttempt, StartupReadCustody};
pub use remote_create_registration::{
    LookupRemoteCreateRuntime, RemoteCreateRefusal, RemoteCreateRuntimeTarget,
    RunAdmittedRemoteCreate, remote_create_execution_failed, remote_create_executor,
    remote_create_full_access_forbidden,
};
pub use session_approval_status::{
    FullAccessApprovalInput, FullAccessTargetInput, SessionApprovalAction,
    SessionApprovalCallRefusal, SessionApprovalStanding, SessionApprovalSummary,
};
pub use session_read_directory::{LiveSessions, StoredSessionReadDirectory};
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
    default_workspace: Result<Option<WorkspaceId>, RegistrationFailure>,
    read_custody: StartupReadCustody,
    local_records: LocalApprovalRecordCache,
    /// Running title lanes; a lane is retired when its registration ends.
    title_lanes: session_title_lanes::TitleLanes,
    #[cfg(any(test, feature = "test-support"))]
    before_initial: RegistrationPause,
    #[cfg(any(test, feature = "test-support"))]
    before_recovery: RegistrationPause,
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
    authority: ProviderStartAuthority<WorkspaceId>,
    link: RegisteredWorkLink,
}

impl AdmittedProviderStart {
    pub fn operation_id(&self) -> &collaboration_protocol::OperationId {
        &self.request.operation_id
    }
}

pub enum ProviderStartAuthority<OperatorWorkspace = OperatorWorkspaceSelection> {
    Operator {
        workspace: OperatorWorkspace,
    },
    Session {
        creator: SessionRef,
        workspace: Option<WorkspaceId>,
        delegate: bool,
    },
    CentralGrant {
        grant: fleet_identity_protocol::SessionCreateGrant,
        workspace: WorkspaceId,
        parent: Option<CentralSessionId>,
    },
}

pub enum OperatorWorkspaceSelection {
    Named(WorkspaceId),
    RouterDefault,
}

pub struct ProviderLaunchRegistration {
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
        default_workspace: Result<Option<DefaultSessionWorkspace>, InvalidDefaultSessionWorkspace>,
    ) -> Self {
        Self {
            calls,
            custody,
            store,
            credentials,
            clock,
            default_workspace: default_workspace
                .map(|workspace| workspace.map(|workspace| workspace.0))
                .map_err(|_| RegistrationFailure::RouterDefaultWorkspaceInvalid),
            read_custody: StartupReadCustody::default(),
            local_records: LocalApprovalRecordCache::default(),
            title_lanes: session_title_lanes::TitleLanes::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_initial: RegistrationPause::default(),
            #[cfg(any(test, feature = "test-support"))]
            before_recovery: RegistrationPause::default(),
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

    #[cfg(any(test, feature = "test-support"))]
    pub fn admit_fixture_start(
        &self,
        request: ConversationCreateRequest,
        authority: ProviderStartAuthority,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        self.admit_exact_start(request, authority)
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

    pub async fn prepare_start(
        &self,
        admitted: AdmittedProviderStart,
    ) -> Result<(ConversationCreateRequest, PreparedRegistration), RegistrationFailure> {
        let AdmittedProviderStart {
            request,
            authority,
            link,
        } = admitted;
        if self.registered_link().as_ref().ok() != Some(&link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        let provider = String::from(request.endpoint.endpoint_id.clone());
        let agent_program = match ProviderKind::from_canonical_endpoint_id(&provider) {
            Some(ProviderKind::ClaudeCode) => StoredHarness::Claude,
            Some(ProviderKind::Cursor) => StoredHarness::Cursor,
            Some(ProviderKind::Antigravity) => StoredHarness::Antigravity,
            None => {
                return Err(RegistrationFailure::UnsupportedProgram);
            }
        };
        let WorkStartFacts {
            workspace,
            creator,
            session_kind,
        } = self.start_facts(&link, authority).await?;
        let enrollment = link.enrollment();
        let attachment = ProviderRegistrationAttachment {
            machine_id: enrollment.machine_id.clone(),
            organization_id: enrollment
                .organization_id
                .as_str()
                .parse()
                .map_err(|_| RegistrationFailure::Store)?,
            enrollment_id: enrollment
                .enrollment_id
                .as_str()
                .parse()
                .map_err(|_| RegistrationFailure::Store)?,
            workspace_id: workspace,
        };
        let registration_creator = match (&creator, &session_kind) {
            (SessionCreator::RouterOperator {}, _)
            | (SessionCreator::CentralGrant { .. }, StoredSessionKind::Ordinary {}) => {
                ProviderRegistrationCreator::RouterOperator
            }
            (SessionCreator::Session { session_id, .. }, _) => {
                ProviderRegistrationCreator::Session {
                    central_session_id: session_id.clone(),
                }
            }
            (SessionCreator::CentralGrant { .. }, StoredSessionKind::Delegate { parent }) => {
                ProviderRegistrationCreator::Session {
                    central_session_id: parent.clone(),
                }
            }
            // Only a directly opened chat is admitted by approval; a
            // Host-launched provider session never registers that way.
            (SessionCreator::SessionAdmissionApproval { .. }, _) => {
                return Err(RegistrationFailure::Authority);
            }
        };
        let launch = ProviderRegistrationLaunch {
            agent_program,
            creator: registration_creator,
            session_kind,
        };
        Ok((
            request,
            PreparedRegistration {
                registrar: self.clone(),
                link,
                attachment,
                launch,
                creator,
            },
        ))
    }

    async fn start_facts(
        &self,
        link: &RegisteredWorkLink,
        authority: ProviderStartAuthority<WorkspaceId>,
    ) -> Result<WorkStartFacts, RegistrationFailure> {
        let (creator, workspace, delegate) = match authority {
            ProviderStartAuthority::Operator { workspace } => {
                return Ok(WorkStartFacts {
                    workspace,
                    creator: SessionCreator::RouterOperator {},
                    session_kind: StoredSessionKind::Ordinary {},
                });
            }
            ProviderStartAuthority::Session {
                creator,
                workspace,
                delegate,
            } => (creator, workspace, delegate),
            ProviderStartAuthority::CentralGrant {
                grant,
                workspace,
                parent,
            } => {
                let session_kind = match parent {
                    Some(parent) => StoredSessionKind::Delegate { parent },
                    None => StoredSessionKind::Ordinary {},
                };
                return Ok(WorkStartFacts {
                    workspace,
                    creator: SessionCreator::CentralGrant { grant },
                    session_kind,
                });
            }
        };
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(&creator)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        if state.is_none() {
            // No Router-launched registration: the creator may be an admitted interactive
            // session whose credential lives only in `credentials.sqlite`.
            let facts = self
                .interactive_sessions()
                .creator_facts(link, &creator)
                .await?
                .ok_or(RegistrationFailure::Authority)?;
            return session_start_facts(
                facts.central_session_id,
                facts.workspace_id,
                PresentedSessionSecret::Secret {
                    secret: facts.secret,
                },
                workspace,
                delegate,
            );
        }
        let Some(ProviderRegistrationState::Registered {
            attachment,
            binding,
        }) = state
        else {
            return Err(RegistrationFailure::Authority);
        };
        if !attachment_uses_link(&attachment, link) {
            return Err(RegistrationFailure::Authority);
        }
        let secret = match self.open_binding(&creator, &attachment, &binding).await {
            Ok(secret) => secret,
            Err(failure) => {
                let _ended = self
                    .end(
                        link,
                        &creator,
                        &attachment,
                        EndSessionTarget::CentralId {
                            session_id: binding.central_session_id,
                            attachment_generation:
                                fleet_identity_protocol::AttachmentGeneration::INITIAL,
                        },
                        RouterEndCause::GivenUp {},
                    )
                    .await;
                return Err(failure);
            }
        };
        session_start_facts(
            binding.central_session_id,
            attachment.workspace_id,
            PresentedSessionSecret::Secret { secret },
            workspace,
            delegate,
        )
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
    ) -> Result<fleet_identity_protocol::SessionSecret, RegistrationFailure> {
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&binding.central_session_id)
            .await
            .map_err(|_| RegistrationFailure::Authority)?
            .ok_or(RegistrationFailure::Authority)?;
        if !credential_matches_binding(&credential, target, attachment, binding) {
            return Err(RegistrationFailure::Authority);
        }
        let context = secret_context(target, attachment, &binding.central_session_id)?;
        self.unseal_secret(&context, credential.sealed_secret())
            .await
            .map_err(|_| RegistrationFailure::Authority)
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

struct WorkStartFacts {
    workspace: WorkspaceId,
    creator: SessionCreator,
    session_kind: StoredSessionKind,
}

/// The start facts for a session requested by a live parent with Central id `parent`,
/// itself admitted to `parent_workspace`.
fn session_start_facts(
    parent: CentralSessionId,
    parent_workspace: WorkspaceId,
    presented: PresentedSessionSecret,
    workspace: Option<WorkspaceId>,
    delegate: bool,
) -> Result<WorkStartFacts, RegistrationFailure> {
    let session_kind = if delegate {
        StoredSessionKind::Delegate {
            parent: parent.clone(),
        }
    } else {
        StoredSessionKind::Ordinary {}
    };
    let workspace = match (workspace, delegate) {
        (Some(selected), _) => selected,
        (None, true) => parent_workspace,
        (None, false) => return Err(RegistrationFailure::WorkspaceRequired),
    };
    Ok(WorkStartFacts {
        workspace,
        creator: SessionCreator::Session {
            session_id: parent,
            presented,
        },
        session_kind,
    })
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
        self.registrar
            .store
            .lock()
            .await
            .record_provider_launch(&record, &self.attachment, &self.launch)
            .await
            .map_err(|error| match error {
                switchboard_session_store::ProviderOperationStoreError::SessionIdCollision => {
                    RegistrationFailure::AlreadyRegistered
                }
                _ => RegistrationFailure::Store,
            })?;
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
