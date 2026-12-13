#![forbid(unsafe_code)]
//! Resolve a live launch's workspace, creator and harness before starting it.

use super::{
    AdmittedProviderStart, PreparedRegistration, ProviderSessionRegistration,
    ProviderStartAuthority, RegistrationFailure, attachment_uses_link,
};
use collaboration_protocol::{ConversationCreateRequest, ProviderKind};
use fleet_identity_protocol::{
    EndSessionTarget, PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use switchboard_message_system::RegisteredWorkLink;
use switchboard_session_store::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, StoredHarness, StoredSessionKind,
};
use workspace_ids::{CentralSessionId, WorkspaceId};

impl ProviderSessionRegistration {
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
