#![forbid(unsafe_code)]
//! Resolve a live launch's workspace, creator and harness before starting it.

use super::{
    AdmittedProviderStart, PreparedRegistration, ProviderSessionRegistration,
    ProviderStartAuthority, RegistrationFailure, attachment_uses_link,
    registration_state::OpenBindingFailure,
};
use central_link_protocol::session_lifecycle_rpc::CheckSessionStartEligibilityRpc;
use collaboration_protocol::{
    ConversationCreateRequest, ProviderIdentity, RequestedSessionKind, RouterAccess,
};
use fleet_identity_protocol::{
    CheckSessionStartEligibility, RegisterSessionRefusal, RemoteSessionAccess,
    SessionStartEligibility, SessionStartExecution, StartAuthority,
};
use fleet_identity_protocol::{
    EndSessionTarget, PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use switchboard_message_system::CentralWorkOutcome;
use switchboard_message_system::RegisteredWorkLink;
use switchboard_session_store_contracts::{
    ManagedEndpoint, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, StoredHarness, StoredSessionKind,
};
use workspace_ids::{CentralSessionId, WorkspaceId};

impl AdmittedProviderStart {
    pub fn request(&self) -> &ConversationCreateRequest {
        &self.request
    }

    /// Only a signed-in person receives a Central grant without a creating session.
    #[must_use]
    pub fn is_person_create(&self) -> bool {
        matches!(
            self.authority,
            ProviderStartAuthority::CentralGrant {
                parent: None,
                session_creator: None,
                ..
            }
        )
    }

    pub fn operation_id(&self) -> &collaboration_protocol::OperationId {
        &self.request.operation_id
    }
}

impl ProviderSessionRegistration {
    /// The command adapter has matched the ticket holder to this Mac's enrolled owner.
    /// Resolve the workspace from the registered parent, never from request text.
    pub async fn prepare_owner_fork(
        &self,
        record: &switchboard_session_store_contracts::ProviderSessionRecord,
    ) -> Result<super::ProviderLaunchRegistration, RegistrationFailure> {
        use switchboard_session_store_contracts::{
            ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
        };
        let attachment = match self
            .store
            .lock()
            .await
            .provider_registration_state(&record.target)
            .await
            .map_err(|_| RegistrationFailure::Store)?
        {
            Some(
                ProviderRegistrationState::Registered { attachment, .. }
                | ProviderRegistrationState::Ended {
                    attachment,
                    ending:
                        ProviderSessionEnding::Settled {
                            settlement:
                                StoredSessionSettlement::Ended {
                                    cause: StoredEndCause::EndedForGood {},
                                    ..
                                },
                            ..
                        },
                },
            ) => attachment,
            _ => return Err(RegistrationFailure::Authority),
        };
        let link = self
            .registered_link()
            .map_err(|_| RegistrationFailure::LinkChanged)?;
        if !attachment_uses_link(&attachment, &link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        let request = ConversationCreateRequest {
            session_kind: None,
            operation_id: collaboration_protocol::OperationId::generate(),
            endpoint: record.target.endpoint.clone(),
            generation: None,
            working_directory: record.working_directory.clone(),
            created_by: record.created_by.clone(),
            approver: record.approver.clone(),
            requested_policy: record.requested_policy.clone(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: record.resume.requested_mode.clone(),
                ..Default::default()
            }),
            work_roots: record.resume.work_roots.clone().unwrap_or_default(),
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let admitted = AdmittedProviderStart {
            request,
            authority: ProviderStartAuthority::Operator {
                workspace: super::OperatorWorkspaceSelection::Named(attachment.workspace_id),
            },
            link,
        };
        let (_, prepared) = self.prepare_start(admitted).await?;
        let mut child = record.clone();
        child.resume.empty_unprompted = false;
        child.desired_state = switchboard_session_store_contracts::SessionDesiredState::Open;
        let mut opening = prepared.with_record(move |target, now| {
            child.target = target;
            child.updated_at_ms = now;
            child
        });
        // Managed Claude restores a saved session through its durable profile,
        // even when the worker that received the native fork is no longer live.
        opening.fork_profile = self
            .store
            .lock()
            .await
            .account_profile_pin(&record.target)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        Ok(opening)
    }

    pub async fn prepare_start(
        &self,
        admitted: AdmittedProviderStart,
    ) -> Result<(ConversationCreateRequest, PreparedRegistration), RegistrationFailure> {
        let AdmittedProviderStart {
            mut request,
            authority,
            link,
        } = admitted;
        if self.registered_link().as_ref().ok() != Some(&link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        let endpoint_id = String::from(request.endpoint.endpoint_id.clone());
        let endpoint =
            ManagedEndpoint::parse(&endpoint_id).ok_or(RegistrationFailure::UnsupportedProgram)?;
        let agent_program = endpoint.expected_harness();
        let grant_creator = match &authority {
            ProviderStartAuthority::CentralGrant {
                session_creator, ..
            } => session_creator.clone(),
            _ => None,
        };
        let WorkStartFacts {
            workspace,
            creator,
            session_kind,
        } = self.start_facts(&link, authority, &request).await?;
        let authority = match &creator {
            SessionCreator::RouterOperator {} => Some(StartAuthority::RouterOperator {}),
            SessionCreator::Session {
                session_id,
                presented,
            } if matches!(session_kind, StoredSessionKind::Ordinary {}) => {
                Some(StartAuthority::SessionOrdinary {
                    session_id: session_id.clone(),
                    presented: presented.clone(),
                })
            }
            SessionCreator::Session {
                session_id,
                presented,
            } => Some(StartAuthority::Session {
                session_id: session_id.clone(),
                presented: presented.clone(),
            }),
            SessionCreator::CentralGrant { .. } => None, // Already checked before run_admitted.
            SessionCreator::SessionAdmissionApproval { .. } => {
                return Err(RegistrationFailure::Authority);
            }
        };
        if let Some(authority) = authority {
            let execution = execution_for_endpoint(&request, &endpoint)?;
            let agent_program = match agent_program {
                StoredHarness::Claude => fleet_identity_protocol::HarnessKind::Claude,
                StoredHarness::Antigravity => fleet_identity_protocol::HarnessKind::Antigravity,
                StoredHarness::Cursor => fleet_identity_protocol::HarnessKind::Cursor,
                StoredHarness::Codex => fleet_identity_protocol::HarnessKind::Codex,
            };
            self.check_start(
                &link,
                CheckSessionStartEligibility {
                    authority,
                    agent_program,
                    workspace_id: workspace.clone(),
                    execution,
                },
            )
            .await?;
        }
        if self.registered_link().as_ref().ok() != Some(&link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        if let SessionCreator::Session { session_id, .. } = &creator
            && matches!(session_kind, StoredSessionKind::Ordinary {})
        {
            let actor =
                ProviderIdentity::try_human(format!("central-session:{}", session_id.as_str()))
                    .map_err(|_| RegistrationFailure::Authority)?;
            request.created_by = actor.clone();
            request.approver = actor;
        }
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
        // RouterOperator also records an ordinary owner-grant launch for recovery.
        // It is Mac-side authority, never evidence that a face client was launched.
        let registration_creator = match (&creator, &session_kind) {
            (SessionCreator::CentralGrant { .. }, StoredSessionKind::Ordinary {}) => {
                match grant_creator {
                    Some(central_session_id) => {
                        ProviderRegistrationCreator::Session { central_session_id }
                    }
                    None => ProviderRegistrationCreator::RouterOperator,
                }
            }
            (SessionCreator::RouterOperator {}, _) => ProviderRegistrationCreator::RouterOperator,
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
            central_grant_origin: matches!(creator, SessionCreator::CentralGrant { .. }),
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
        authority: ProviderStartAuthority,
        request: &ConversationCreateRequest,
    ) -> Result<WorkStartFacts, RegistrationFailure> {
        let (creator, workspace, requested_kind) = match authority {
            ProviderStartAuthority::Operator { workspace } => {
                if request.session_kind == Some(RequestedSessionKind::Delegate) {
                    return Err(RegistrationFailure::Refused(
                        RegisterSessionRefusal::ParentNotValid {},
                    ));
                }
                let workspace = match workspace {
                    crate::OperatorWorkspaceSelection::Named(id) => id,
                    crate::OperatorWorkspaceSelection::RouterDefault => {
                        let cwd = String::from(request.working_directory.clone());
                        crate::session_workspace_resolution::resolve_new(
                            &self.calls,
                            link,
                            self.preferences.as_ref(),
                            &cwd,
                            self.clock.as_ref(),
                        )
                        .await
                        .map_err(RegistrationFailure::Selection)?
                        .workspace_id
                    }
                };
                return Ok(WorkStartFacts {
                    workspace,
                    creator: SessionCreator::RouterOperator {},
                    session_kind: StoredSessionKind::Ordinary {},
                });
            }
            ProviderStartAuthority::Session {
                creator,
                workspace,
                session_kind,
            } => (creator, workspace, session_kind),
            ProviderStartAuthority::CentralGrant {
                grant,
                workspace,
                parent,
                session_creator: _,
                execution,
            } => {
                let session_kind = match parent {
                    Some(parent) => StoredSessionKind::Delegate { parent },
                    None => StoredSessionKind::Ordinary {},
                };
                return Ok(WorkStartFacts {
                    workspace,
                    creator: SessionCreator::CentralGrant { grant, execution },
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
                requested_kind,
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
            Err(OpenBindingFailure::Transient(failure)) => return Err(failure),
            Err(OpenBindingFailure::Permanent(failure)) => {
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
            requested_kind,
        )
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
    requested_kind: RequestedSessionKind,
) -> Result<WorkStartFacts, RegistrationFailure> {
    if workspace.is_some_and(|selected| selected != parent_workspace) {
        return Err(RegistrationFailure::Refused(
            RegisterSessionRefusal::CrossWorkspaceDelegateDenied {},
        ));
    }
    let workspace = parent_workspace;
    let session_kind = match requested_kind {
        RequestedSessionKind::Delegate => StoredSessionKind::Delegate {
            parent: parent.clone(),
        },
        RequestedSessionKind::Ordinary => StoredSessionKind::Ordinary {},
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

pub(super) fn execution_for_start(
    request: &ConversationCreateRequest,
) -> Result<SessionStartExecution, RegistrationFailure> {
    let endpoint_id = String::from(request.endpoint.endpoint_id.clone());
    let endpoint =
        ManagedEndpoint::parse(&endpoint_id).ok_or(RegistrationFailure::UnsupportedProgram)?;
    execution_for_endpoint(request, &endpoint)
}

fn execution_for_endpoint(
    request: &ConversationCreateRequest,
    endpoint: &ManagedEndpoint,
) -> Result<SessionStartExecution, RegistrationFailure> {
    let requested_mode = request
        .settings
        .as_ref()
        .and_then(|settings| settings.mode.clone());
    let mode = match (requested_mode, endpoint) {
        (Some(mode), _) => mode,
        (None, ManagedEndpoint::CodexLocal) => "auto".to_owned(),
        (None, ManagedEndpoint::Provider(_)) => return Err(RegistrationFailure::Authority),
    };
    let access = match request.requested_policy.access {
        RouterAccess::WriteRestricted => RemoteSessionAccess::WriteRestricted,
        RouterAccess::WorkspaceWrite => RemoteSessionAccess::WorkspaceWrite,
    };
    SessionStartExecution::new(request.operation_id.as_str().to_owned(), mode, access)
        .map_err(|_| RegistrationFailure::Authority)
}

impl ProviderSessionRegistration {
    pub(super) async fn check_start(
        &self,
        link: &RegisteredWorkLink,
        proposal: CheckSessionStartEligibility,
    ) -> Result<(), RegistrationFailure> {
        let answer = self
            .calls
            .call_on::<CheckSessionStartEligibilityRpc>(
                link,
                link.enrollment().organization_id.clone(),
                proposal,
                self.clock.monotonic_now().after(crate::CALL_BUDGET),
            )
            .await;
        if self.registered_link().as_ref().ok() != Some(link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        match answer {
            CentralWorkOutcome::Answered(SessionStartEligibility::Eligible { .. }) => Ok(()),
            CentralWorkOutcome::Answered(SessionStartEligibility::Refused { reason }) => {
                Err(RegistrationFailure::Refused(reason))
            }
            _ => Err(RegistrationFailure::LinkChanged),
        }
    }
}
