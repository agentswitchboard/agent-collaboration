//! Register one session in one transaction, keyed by its address (D57).
//!
//! The creator is admitted first, in R5's order; then the kind and parent;
//! then the workspace (R48, R49); only then is the address read and the
//! session machine asked.
use super::{
    SessionCallOutcome, SessionLookupScope, SessionSecretSource, SessionService,
    SessionServiceError,
};
use crate::{
    AuthenticatedRemoteCreateParent, CentralCreateGrantAuthority, CentralCreateGrantConsumer,
    NoCentralCreateGrants, ParentAttachmentFence, RecordedSessionCreator, RegisteredSession,
    RemoteCreateAuthorizationRefusal, SessionEvent, SessionLaunch, SessionReceipt, SessionState,
};
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind, SessionProofRefusal,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{
    SessionWorkspaceStanding, link_authority::ValidatedMachineConnection,
    read_session_workspace_standing,
};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

/// Who asked for the session, once admitted.
enum AdmittedCreator {
    Operator,
    /// A live session of this machine that presented its own secret.
    Session(Box<RegisteredSession>),
    /// A single-use central grant issued for a remote Owner create.
    CentralOwnerGrant,
    /// A single-use central grant issued for a remote Parent create, carrying
    /// the parent session rechecked inside the registration transaction.
    CentralParentGrant(Box<RegisteredSession>),
}

impl AdmittedCreator {
    fn identity(&self) -> RecordedSessionCreator {
        match self {
            Self::Operator | Self::CentralOwnerGrant => RecordedSessionCreator::Operator,
            Self::Session(session) | Self::CentralParentGrant(session) => {
                RecordedSessionCreator::Session(session.launch.session_id.clone())
            }
        }
    }

    /// A delegate is asked for by its parent, an ordinary session; a delegate
    /// asks for nothing; the operator starts only ordinary sessions.
    fn allows(&self, proposed: &SessionKind) -> Result<(), RegisterSessionRefusal> {
        match (self, proposed) {
            (Self::Session(creator) | Self::CentralParentGrant(creator), _)
                if matches!(creator.launch.kind, SessionKind::Delegate { .. }) =>
            {
                Err(RegisterSessionRefusal::CreatorNotAllowed {})
            }
            (
                Self::Operator | Self::Session(_) | Self::CentralOwnerGrant,
                SessionKind::Ordinary {},
            ) => Ok(()),
            (
                Self::Session(creator) | Self::CentralParentGrant(creator),
                SessionKind::Delegate { parent },
            ) if parent == &creator.launch.session_id => Ok(()),
            (
                Self::Operator
                | Self::Session(_)
                | Self::CentralOwnerGrant
                | Self::CentralParentGrant(_),
                SessionKind::Ordinary {} | SessionKind::Delegate { .. },
            ) => Err(RegisterSessionRefusal::ParentNotValid {}),
        }
    }
}

enum CreatorAdmission {
    Admitted(AdmittedCreator),
    Answer(RegisterFleetSessionReply),
}

impl<Transaction: OrganizationTransaction> SessionService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub async fn register(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: RegisterFleetSession,
        context: &mut Context<'_>,
        secrets: &mut impl SessionSecretSource,
    ) -> Result<SessionCallOutcome<RegisterFleetSessionReply>, SessionServiceError> {
        self.register_with_grants(
            connection,
            request,
            context,
            secrets,
            &NoCentralCreateGrants,
        )
        .await
    }

    pub async fn register_with_grants(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: RegisterFleetSession,
        context: &mut Context<'_>,
        secrets: &mut impl SessionSecretSource,
        grants: &dyn CentralCreateGrantConsumer,
    ) -> Result<SessionCallOutcome<RegisterFleetSessionReply>, SessionServiceError> {
        if self.repository.tx.organization_id() != connection.organization_id() {
            return Ok(SessionCallOutcome::Revoked);
        }
        let caller = &SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if !self.is_current(caller).await? {
            return Ok(SessionCallOutcome::Revoked);
        }
        let answer = |reply| Ok(SessionCallOutcome::Answered(reply));
        let refuse = |reason| answer(RegisterFleetSessionReply::Refused { reason });
        let creator = match self
            .admit_creator(connection, caller, &request, context.now, grants)
            .await?
        {
            CreatorAdmission::Admitted(creator) => creator,
            CreatorAdmission::Answer(reply) => return answer(reply),
        };
        if let Err(reason) = creator.allows(&request.session_kind) {
            return refuse(reason);
        }
        // `allows` admitted a delegate only from its parent, the creator.
        let parent_workspace = match (&request.session_kind, &creator) {
            (
                SessionKind::Delegate { .. },
                AdmittedCreator::Session(parent) | AdmittedCreator::CentralParentGrant(parent),
            ) => Some(parent.launch.workspace_id.clone()),
            (
                SessionKind::Delegate { .. },
                AdmittedCreator::Operator | AdmittedCreator::CentralOwnerGrant,
            )
            | (SessionKind::Ordinary {}, _) => None,
        };
        let workspace_id = match self
            .resolve_workspace(caller, parent_workspace, request.workspace_id)
            .await?
        {
            Ok(workspace_id) => workspace_id,
            Err(reason) => return refuse(reason),
        };
        let prior = self
            .repository
            .by_address(&caller.machine_id, &request.agent_session_id)
            .await?;
        let historical = self.historical_end(caller, &prior).await?;
        let launch = SessionLaunch {
            session_id: CentralSessionId::try_from(context.ids.next_id().to_string())
                .map_err(|_| SessionServiceError::InvalidSessionId)?,
            machine_id: caller.machine_id.clone(),
            enrollment_id: caller.enrollment_id.clone(),
            agent_session_id: request.agent_session_id,
            workspace_id,
            creator: creator.identity(),
            agent_program: request.agent_program,
            kind: request.session_kind,
        };
        let receipt = self
            .apply(
                prior,
                SessionEvent::Register {
                    launch,
                    mode: request.mode,
                    candidate_secret: secrets.new_session_secret()?,
                },
                historical,
                context,
            )
            .await?;
        let SessionReceipt::Register(reply) = receipt else {
            return Err(corrupt("actor_machine_sessions.register_receipt").into());
        };
        // The creator's secret is used only by a register that wrote the new
        // session, and is confirmed in that same transaction (F9). A refused,
        // duplicate or ended-address register writes nothing.
        if let (RegisterFleetSessionReply::Registered { .. }, AdmittedCreator::Session(creator)) =
            (&reply, creator)
        {
            self.confirm_secret(*creator, context).await?;
        }
        answer(reply)
    }

    /// Authenticate a live non-delegate Parent session on `connection` and check target-machine
    /// workspace standing + bilateral collaboration before Central mints a remote-create grant.
    pub async fn authorize_parent_remote_create(
        &mut self,
        connection: &ValidatedMachineConnection,
        parent_session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        target_machine_id: &MachineId,
        requested_workspace: Option<WorkspaceId>,
        context: &mut Context<'_>,
    ) -> Result<
        Result<AuthenticatedRemoteCreateParent, RemoteCreateAuthorizationRefusal>,
        StoreFailure,
    > {
        let live = match self
            .checked_session(connection, parent_session_id, presented, None)
            .await?
        {
            Ok(live) => live,
            Err(SessionProofRefusal::SessionEnded) => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::ParentNotActive));
            }
            Err(SessionProofRefusal::WorkspaceNotAllowed) => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed));
            }
            Err(
                SessionProofRefusal::NoSecret
                | SessionProofRefusal::NoSuchSession
                | SessionProofRefusal::WrongSecret,
            ) => {
                return Ok(Err(
                    RemoteCreateAuthorizationRefusal::AuthenticationRequired,
                ));
            }
        };
        if matches!(live.launch.kind, SessionKind::Delegate { .. }) {
            return Ok(Err(RemoteCreateAuthorizationRefusal::ParentIsDelegate));
        }
        let parent_workspace = live.launch.workspace_id.clone();
        let parent_attachment = ParentAttachmentFence {
            machine_id: live.launch.machine_id.clone(),
            enrollment_id: live.launch.enrollment_id.clone(),
            agent_session_id: live.launch.agent_session_id.clone(),
        };
        let resolved_workspace = requested_workspace.unwrap_or_else(|| parent_workspace.clone());
        if let Err(refusal) = self
            .check_target_workspace(
                target_machine_id,
                Some(&parent_workspace),
                &resolved_workspace,
            )
            .await?
        {
            return Ok(Err(refusal));
        }
        self.confirm_secret(live, context).await?;
        Ok(Ok(AuthenticatedRemoteCreateParent {
            parent_central_session_id: parent_session_id.clone(),
            parent_attachment,
            resolved_workspace_id: resolved_workspace,
        }))
    }

    /// Check that an Owner-selected workspace is active and allowed on `target_machine_id`
    /// before Central mints an Owner remote-create grant.
    pub async fn authorize_owner_remote_create_workspace(
        &mut self,
        target_machine_id: &MachineId,
        workspace_id: &WorkspaceId,
    ) -> Result<Result<(), RemoteCreateAuthorizationRefusal>, StoreFailure> {
        self.check_target_workspace(target_machine_id, None, workspace_id)
            .await
    }

    async fn check_target_workspace(
        &mut self,
        target_machine_id: &MachineId,
        parent_workspace: Option<&WorkspaceId>,
        workspace_id: &WorkspaceId,
    ) -> Result<Result<(), RemoteCreateAuthorizationRefusal>, StoreFailure> {
        match read_session_workspace_standing(self.repository.tx, target_machine_id, workspace_id)
            .await?
        {
            SessionWorkspaceStanding::Allowed => {}
            SessionWorkspaceStanding::Missing => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotFound));
            }
            SessionWorkspaceStanding::NotActive => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotActive));
            }
            SessionWorkspaceStanding::NotAllowed => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed));
            }
        }
        if let Some(parent) = parent_workspace
            && parent != workspace_id
            && !self
                .repository
                .workspaces_collaborate(parent, workspace_id)
                .await?
        {
            return Ok(Err(
                RemoteCreateAuthorizationRefusal::WorkspaceCollaborationRequired,
            ));
        }
        Ok(Ok(()))
    }

    /// R5's order: no secret; no such session (also another machine's); session
    /// ended; wrong secret. A creator whose machine may no longer use its
    /// workspace is refused (R48). This only reads; `register` confirms the
    /// creator's secret when it writes the new session.
    async fn admit_creator(
        &mut self,
        connection: &ValidatedMachineConnection,
        caller: &SessionLookupScope,
        request: &RegisterFleetSession,
        now: central_engine_model::EngineTime,
        grants: &dyn CentralCreateGrantConsumer,
    ) -> Result<CreatorAdmission, StoreFailure> {
        let (session_id, presented) = match &request.creator {
            SessionCreator::RouterOperator {} => {
                return Ok(CreatorAdmission::Admitted(AdmittedCreator::Operator));
            }
            SessionCreator::Session {
                session_id,
                presented,
            } => (session_id, presented),
            SessionCreator::CentralGrant { grant } => {
                return self
                    .admit_central_grant(connection, caller, request, grant, now, grants)
                    .await;
            }
        };
        match self
            .check_session_proof(caller, session_id, presented, None)
            .await?
        {
            Ok(live) => Ok(CreatorAdmission::Admitted(AdmittedCreator::Session(
                Box::new(live),
            ))),
            Err(reason) => Ok(CreatorAdmission::Answer(match reason {
                SessionProofRefusal::NoSecret => RegisterFleetSessionReply::NoSecret {},
                SessionProofRefusal::NoSuchSession => RegisterFleetSessionReply::NoSuchSession {},
                SessionProofRefusal::SessionEnded => RegisterFleetSessionReply::SessionEnded {},
                SessionProofRefusal::WrongSecret => RegisterFleetSessionReply::WrongSecret {},
                SessionProofRefusal::WorkspaceNotAllowed => RegisterFleetSessionReply::Refused {
                    reason: RegisterSessionRefusal::WorkspaceNotAllowed {},
                },
            })),
        }
    }

    /// Consume a single-use central create grant inside the target registration transaction
    /// and recheck all authority + Lane 3 old-host fencing invariants against live DB state.
    async fn admit_central_grant(
        &mut self,
        connection: &ValidatedMachineConnection,
        caller: &SessionLookupScope,
        request: &RegisterFleetSession,
        grant: &fleet_identity_protocol::SessionCreateGrant,
        now: central_engine_model::EngineTime,
        grants: &dyn CentralCreateGrantConsumer,
    ) -> Result<CreatorAdmission, StoreFailure> {
        // CentralGrant is create-only (never accepted for crash recovery).
        if !matches!(request.mode, RegisterMode::Initial {}) {
            return Ok(CreatorAdmission::Answer(
                RegisterFleetSessionReply::Refused {
                    reason: RegisterSessionRefusal::CreatorNotAllowed {},
                },
            ));
        }
        let Some(consumed) = grants.consume_grant(
            grant,
            connection.organization_id(),
            &caller.machine_id,
            &caller.enrollment_id,
            now,
        ) else {
            return Ok(CreatorAdmission::Answer(
                RegisterFleetSessionReply::WrongSecret {},
            ));
        };
        if request.agent_program != consumed.agent_program
            || request.workspace_id.as_ref() != Some(&consumed.workspace_id)
        {
            return Ok(CreatorAdmission::Answer(
                RegisterFleetSessionReply::Refused {
                    reason: RegisterSessionRefusal::CreatorNotAllowed {},
                },
            ));
        }
        match consumed.authority {
            CentralCreateGrantAuthority::Owner => Ok(CreatorAdmission::Admitted(
                AdmittedCreator::CentralOwnerGrant,
            )),
            CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id,
                parent_attachment,
            } => {
                let SessionKind::Delegate { parent } = &request.session_kind else {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::Refused {
                            reason: RegisterSessionRefusal::ParentNotValid {},
                        },
                    ));
                };
                if parent != &parent_central_session_id {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::Refused {
                            reason: RegisterSessionRefusal::ParentNotValid {},
                        },
                    ));
                }
                let state = self
                    .repository
                    .for_approval_chain(&parent_central_session_id)
                    .await?;
                let enrollment_end = self.enrollment_end_of(&state).await?;
                let live_parent = match state.read_at(enrollment_end) {
                    SessionState::Missing => {
                        return Ok(CreatorAdmission::Answer(
                            RegisterFleetSessionReply::NoSuchSession {},
                        ));
                    }
                    SessionState::Ended { .. } => {
                        return Ok(CreatorAdmission::Answer(
                            RegisterFleetSessionReply::SessionEnded {},
                        ));
                    }
                    SessionState::Active(live) => live,
                };
                // Lane 3 old-host fencing: parent must STILL be on the exact authenticating
                // attachment `(machine_id, enrollment_id, agent_session_id)` from grant mint time.
                if live_parent.launch.machine_id != parent_attachment.machine_id
                    || live_parent.launch.enrollment_id != parent_attachment.enrollment_id
                    || live_parent.launch.agent_session_id != parent_attachment.agent_session_id
                {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::SessionEnded {},
                    ));
                }
                let parent_scope = SessionLookupScope {
                    machine_id: live_parent.launch.machine_id.clone(),
                    enrollment_id: live_parent.launch.enrollment_id.clone(),
                };
                if !self.is_current(&parent_scope).await? {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::SessionEnded {},
                    ));
                }
                if matches!(live_parent.launch.kind, SessionKind::Delegate { .. }) {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::Refused {
                            reason: RegisterSessionRefusal::CreatorNotAllowed {},
                        },
                    ));
                }
                if !self.may_use_workspace(&live_parent).await? {
                    return Ok(CreatorAdmission::Answer(
                        RegisterFleetSessionReply::Refused {
                            reason: RegisterSessionRefusal::WorkspaceNotAllowed {},
                        },
                    ));
                }
                Ok(CreatorAdmission::Admitted(
                    AdmittedCreator::CentralParentGrant(Box::new(live_parent)),
                ))
            }
        }
    }

    /// An ordinary session names its workspace; `parent_workspace` is set only
    /// for a delegate. A delegate works in its parent's workspace unless it
    /// names another, which needs the machine's allowance and the two
    /// workspaces working together (R49).
    async fn resolve_workspace(
        &mut self,
        caller: &SessionLookupScope,
        parent_workspace: Option<WorkspaceId>,
        requested: Option<WorkspaceId>,
    ) -> Result<Result<WorkspaceId, RegisterSessionRefusal>, StoreFailure> {
        let (workspace, needs_collaboration) = match (requested, parent_workspace) {
            (None, None) => return Ok(Err(RegisterSessionRefusal::WorkspaceRequired {})),
            (Some(requested), None) => (requested, None),
            (None, Some(parent)) => (parent, None),
            (Some(requested), Some(parent)) => {
                let crosses = (requested != parent).then_some(parent);
                (requested, crosses)
            }
        };
        let refusal = match read_session_workspace_standing(
            self.repository.tx,
            &caller.machine_id,
            &workspace,
        )
        .await?
        {
            SessionWorkspaceStanding::Allowed => None,
            SessionWorkspaceStanding::Missing => Some(RegisterSessionRefusal::WorkspaceNotFound {}),
            SessionWorkspaceStanding::NotActive => {
                Some(RegisterSessionRefusal::WorkspaceNotActive {})
            }
            SessionWorkspaceStanding::NotAllowed => {
                Some(RegisterSessionRefusal::WorkspaceNotAllowed {})
            }
        };
        if let Some(refusal) = refusal {
            return Ok(Err(refusal));
        }
        if let Some(parent) = needs_collaboration
            && !self
                .repository
                .workspaces_collaborate(&parent, &workspace)
                .await?
        {
            return Ok(Err(
                RegisterSessionRefusal::WorkspaceCollaborationRequired {},
            ));
        }
        Ok(Ok(workspace))
    }
}
