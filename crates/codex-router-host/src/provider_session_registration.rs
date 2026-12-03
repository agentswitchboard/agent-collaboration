//! Host-side admission and durable registration for external provider sessions.

use std::{sync::Arc, time::Duration};

use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    session_secret_sealer::{SessionSecretContext, SessionSecretSealer},
};
use collaboration_protocol::{ConversationCreateRequest, ProviderKind, SessionRef};
use fleet_identity_protocol::{
    EndSessionTarget, HarnessKind, PresentedSessionSecret, RegisterSessionRefusal, RouterEndCause,
    SessionCreator, SessionKind,
};
use router_clock::RuntimeClock;
use switchboard_message_system::{
    CentralWorkPort, CentralWorkRefusal, RegisteredWorkLink, WorkLinkEnrollment,
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionRecord,
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

use crate::router_settings::RouterSettingsError;

const CALL_BUDGET: Duration = Duration::from_secs(15);

#[path = "provider_registration_calls.rs"]
mod calls;
#[path = "provider_registration_recovery.rs"]
mod recovery;

#[derive(Clone)]
pub(crate) struct ProviderSessionRegistration {
    calls: CentralWorkPort,
    custody: KeychainDataKeyCustody,
    store: Arc<Mutex<ProviderOperationStore>>,
    clock: Arc<dyn RuntimeClock>,
    default_workspace: Result<Option<WorkspaceId>, RegistrationFailure>,
    read_custody: recovery::StartupReadCustody,
    #[cfg(test)]
    before_initial: RegistrationPause,
    #[cfg(test)]
    before_recovery: RegistrationPause,
}

#[cfg(test)]
type RegistrationHold = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
#[derive(Clone, Default)]
struct RegistrationPause(Arc<std::sync::Mutex<Option<RegistrationHold>>>);

#[cfg(test)]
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
pub(crate) struct AdmittedProviderStart {
    request: ConversationCreateRequest,
    authority: ProviderStartAuthority<WorkspaceId>,
    link: RegisteredWorkLink,
}

impl AdmittedProviderStart {
    pub(crate) fn operation_id(&self) -> &collaboration_protocol::OperationId {
        &self.request.operation_id
    }
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Approvals A5 owns the future public proof intake."
    )
)]
pub(crate) enum ProviderStartAuthority<OperatorWorkspace = OperatorWorkspaceSelection> {
    Operator {
        workspace: OperatorWorkspace,
    },
    Session {
        creator: SessionRef,
        workspace: Option<WorkspaceId>,
        delegate: bool,
    },
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Approvals A5 owns the future public proof intake."
    )
)]
pub(crate) enum OperatorWorkspaceSelection {
    Named(WorkspaceId),
    RouterDefault,
}

pub(crate) struct ProviderLaunchRegistration {
    registrar: ProviderSessionRegistration,
    link: RegisteredWorkLink,
    attachment: ProviderRegistrationAttachment,
    launch: ProviderRegistrationLaunch,
    record: Box<dyn FnOnce(SessionRef, i64) -> ProviderSessionRecord + Send>,
    creator: SessionCreator,
}

#[derive(Clone)]
pub(crate) enum RegistrationFailure {
    LinkChanged,
    WorkspaceRequired,
    RouterDefaultWorkspaceMissing,
    RouterDefaultWorkspaceInvalid,
    Authority,
    UnsupportedProgram,
    AlreadyRegistered,
    AddressEnded,
    Refused(RegisterSessionRefusal),
    Store,
    PossiblySent,
}

impl RegistrationFailure {
    pub(crate) fn message(self) -> &'static str {
        use RegisterSessionRefusal as Refusal;
        match self {
            Self::LinkChanged => "Central's enrolled link changed during this start",
            Self::WorkspaceRequired | Self::Refused(Refusal::WorkspaceRequired {}) => {
                "select a workspace before starting the session"
            }
            Self::RouterDefaultWorkspaceMissing => {
                "set sessions.defaultWorkspaceId in Router settings.jsonc or select a workspace"
            }
            Self::RouterDefaultWorkspaceInvalid => {
                "fix sessions.defaultWorkspaceId in Router settings.jsonc or select a workspace"
            }
            Self::Authority
            | Self::Refused(Refusal::CreatorNotAllowed {} | Refusal::ParentNotValid {}) => {
                "Central did not accept the session creator or delegate parent"
            }
            Self::UnsupportedProgram => "this provider has no Central registration program",
            Self::AlreadyRegistered => "Central already has a session for this provider ID",
            Self::AddressEnded => "Central has already ended this session address",
            Self::Refused(Refusal::WorkspaceNotFound {}) => {
                "Central could not find the selected workspace"
            }
            Self::Refused(Refusal::WorkspaceNotActive {}) => "the selected workspace is inactive",
            Self::Refused(Refusal::WorkspaceNotAllowed {}) => {
                "this Mac has no current allowance for the selected workspace"
            }
            Self::Refused(Refusal::WorkspaceCollaborationRequired {}) => {
                "the delegate workspace requires bilateral collaboration with its parent workspace"
            }
            Self::Store => "the Mac could not save the session registration",
            Self::PossiblySent => {
                "Central may have received the session registration; the session is unavailable"
            }
        }
    }
}

impl ProviderSessionRegistration {
    pub(crate) fn new(
        calls: CentralWorkPort,
        custody: KeychainDataKeyCustody,
        store: Arc<Mutex<ProviderOperationStore>>,
        clock: Arc<dyn RuntimeClock>,
        default_workspace: Result<Option<WorkspaceId>, RouterSettingsError>,
    ) -> Self {
        Self {
            calls,
            custody,
            store,
            clock,
            default_workspace: default_workspace.map_err(|error| {
                tracing::warn!(%error, "Router default session workspace unavailable");
                RegistrationFailure::RouterDefaultWorkspaceInvalid
            }),
            read_custody: recovery::StartupReadCustody::default(),
            #[cfg(test)]
            before_initial: RegistrationPause::default(),
            #[cfg(test)]
            before_recovery: RegistrationPause::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn hold_before_initial_register_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_initial.hold()
    }

    #[cfg(test)]
    pub(crate) fn hold_before_recovery_register_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_recovery.hold()
    }

    pub(crate) fn registered_link(&self) -> Result<RegisteredWorkLink, CentralWorkRefusal> {
        self.calls.registered_link()
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Approvals A5 owns the future public proof intake."
        )
    )]
    pub(crate) fn admit_exact_start(
        &self,
        request: ConversationCreateRequest,
        authority: ProviderStartAuthority,
    ) -> Result<AdmittedProviderStart, RegistrationFailure> {
        let link = self
            .registered_link()
            .map_err(|_| RegistrationFailure::LinkChanged)?;
        let authority = match authority {
            ProviderStartAuthority::Operator { workspace } => {
                let workspace = match workspace {
                    OperatorWorkspaceSelection::Named(workspace) => workspace,
                    OperatorWorkspaceSelection::RouterDefault => self
                        .default_workspace
                        .clone()?
                        .ok_or(RegistrationFailure::RouterDefaultWorkspaceMissing)?,
                };
                ProviderStartAuthority::Operator { workspace }
            }
            ProviderStartAuthority::Session {
                creator,
                workspace,
                delegate,
            } => ProviderStartAuthority::Session {
                creator,
                workspace,
                delegate,
            },
        };
        Ok(AdmittedProviderStart {
            request,
            authority,
            link,
        })
    }

    pub(crate) async fn prepare_start(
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
            Some(ProviderKind::ClaudeCode) => HarnessKind::Claude,
            Some(ProviderKind::Cursor) => HarnessKind::Cursor,
            Some(ProviderKind::Antigravity) | None => {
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
            organization_id: enrollment.organization_id.clone(),
            enrollment_id: enrollment.enrollment_id.clone(),
            workspace_id: workspace,
        };
        let launch = ProviderRegistrationLaunch {
            agent_program,
            session_kind,
            creator: match &creator {
                SessionCreator::RouterOperator {} => ProviderRegistrationCreator::RouterOperator,
                SessionCreator::Session { session_id, .. } => {
                    ProviderRegistrationCreator::Session {
                        central_session_id: session_id.clone(),
                    }
                }
            },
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
                    session_kind: SessionKind::Ordinary {},
                });
            }
            ProviderStartAuthority::Session {
                creator,
                workspace,
                delegate,
            } => (creator, workspace, delegate),
        };
        let state = self
            .store
            .lock()
            .await
            .provider_registration_state(&creator)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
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
                        },
                        RouterEndCause::GivenUp {},
                    )
                    .await;
                return Err(failure);
            }
        };
        let central_id = binding.central_session_id;
        let session_kind = if delegate {
            SessionKind::Delegate {
                parent: central_id.clone(),
            }
        } else {
            SessionKind::Ordinary {}
        };
        let workspace = match (workspace, delegate) {
            (Some(selected), _) => selected,
            (None, true) => attachment.workspace_id,
            (None, false) => return Err(RegistrationFailure::WorkspaceRequired),
        };
        Ok(WorkStartFacts {
            workspace,
            creator: SessionCreator::Session {
                session_id: central_id,
                presented: PresentedSessionSecret::Secret { secret },
            },
            session_kind,
        })
    }

    async fn open_binding(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        binding: &ProviderSessionBinding,
    ) -> Result<fleet_identity_protocol::SessionSecret, RegistrationFailure> {
        let context = secret_context(target, attachment, &binding.central_session_id)?;
        let sealer = SessionSecretSealer::load(&self.custody)
            .await
            .map_err(|_| RegistrationFailure::Authority)?;
        let secret = sealer
            .open(&context, binding.sealed_secret())
            .map_err(|_| RegistrationFailure::Authority)?;
        fleet_identity_protocol::SessionSecret::try_from(secret.expose_secret().to_owned())
            .map_err(|_| RegistrationFailure::Authority)
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
}

struct WorkStartFacts {
    workspace: WorkspaceId,
    creator: SessionCreator,
    session_kind: SessionKind,
}

pub(crate) struct PreparedRegistration {
    registrar: ProviderSessionRegistration,
    link: RegisteredWorkLink,
    attachment: ProviderRegistrationAttachment,
    launch: ProviderRegistrationLaunch,
    creator: SessionCreator,
}

impl PreparedRegistration {
    pub(crate) fn with_record(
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
    pub(crate) fn validate_launch_link(&self) -> Result<(), RegistrationFailure> {
        if self.registrar.registered_link().as_ref().ok() == Some(&self.link) {
            Ok(())
        } else {
            Err(RegistrationFailure::LinkChanged)
        }
    }

    pub(crate) async fn register_opening(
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
        #[cfg(test)]
        self.registrar.before_initial.reached().await;
        self.registrar
            .register(
                &self.link,
                &target,
                &self.attachment,
                self.launch,
                self.creator,
                calls::RegistrationAttempt::Initial(stopped),
            )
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
        && attachment.organization_id == enrollment.organization_id
        && attachment.enrollment_id == enrollment.enrollment_id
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
