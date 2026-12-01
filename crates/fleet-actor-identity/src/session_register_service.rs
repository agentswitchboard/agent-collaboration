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
    RecordedSessionCreator, RegisteredSession, SessionEvent, SessionLaunch, SessionReceipt,
    SessionState,
};
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterSessionRefusal, SessionCreator, SessionKind,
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
use workspace_ids::{CentralSessionId, WorkspaceId};

/// Who asked for the session, once admitted.
enum AdmittedCreator {
    Operator,
    /// A live session of this machine that presented its own secret.
    Session(Box<RegisteredSession>),
}

impl AdmittedCreator {
    fn identity(&self) -> RecordedSessionCreator {
        match self {
            Self::Operator => RecordedSessionCreator::Operator,
            Self::Session(session) => {
                RecordedSessionCreator::Session(session.launch.session_id.clone())
            }
        }
    }

    /// A delegate is asked for by its parent, an ordinary session; a delegate
    /// asks for nothing; the operator starts only ordinary sessions.
    fn allows(&self, proposed: &SessionKind) -> Result<(), RegisterSessionRefusal> {
        match (self, proposed) {
            (Self::Session(creator), _)
                if matches!(creator.launch.kind, SessionKind::Delegate { .. }) =>
            {
                Err(RegisterSessionRefusal::CreatorNotAllowed {})
            }
            (Self::Operator | Self::Session(_), SessionKind::Ordinary {}) => Ok(()),
            (Self::Session(creator), SessionKind::Delegate { parent })
                if parent == &creator.launch.session_id =>
            {
                Ok(())
            }
            (Self::Operator | Self::Session(_), SessionKind::Delegate { .. }) => {
                Err(RegisterSessionRefusal::ParentNotValid {})
            }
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
        let creator = match self.admit_creator(caller, &request.creator).await? {
            CreatorAdmission::Admitted(creator) => creator,
            CreatorAdmission::Answer(reply) => return answer(reply),
        };
        if let Err(reason) = creator.allows(&request.session_kind) {
            return refuse(reason);
        }
        // `allows` admitted a delegate only from its parent, the creator.
        let parent_workspace = match (&request.session_kind, &creator) {
            (SessionKind::Delegate { .. }, AdmittedCreator::Session(parent)) => {
                Some(parent.launch.workspace_id.clone())
            }
            (SessionKind::Delegate { .. }, AdmittedCreator::Operator)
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

    /// R5's order: no secret; no such session (also another machine's); session
    /// ended; wrong secret. A creator whose machine may no longer use its
    /// workspace is refused (R48). This only reads; `register` confirms the
    /// creator's secret when it writes the new session.
    async fn admit_creator(
        &mut self,
        caller: &SessionLookupScope,
        source: &SessionCreator,
    ) -> Result<CreatorAdmission, StoreFailure> {
        let (session_id, secret) = match source {
            SessionCreator::RouterOperator {} => {
                return Ok(CreatorAdmission::Admitted(AdmittedCreator::Operator));
            }
            SessionCreator::Session {
                presented: PresentedSessionSecret::Nothing {},
                ..
            } => {
                return Ok(CreatorAdmission::Answer(
                    RegisterFleetSessionReply::NoSecret {},
                ));
            }
            SessionCreator::Session {
                session_id,
                presented: PresentedSessionSecret::Secret { secret },
            } => (session_id, secret),
        };
        let state = self
            .repository
            .by_id(&caller.machine_id, session_id)
            .await?;
        let historical = self.historical_end(caller, &state).await?;
        let live = match state.read_at(historical) {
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
        if !live.secret_hash.matches(secret) {
            return Ok(CreatorAdmission::Answer(
                RegisterFleetSessionReply::WrongSecret {},
            ));
        }
        if !self.may_use_workspace(&live).await? {
            return Ok(CreatorAdmission::Answer(
                RegisterFleetSessionReply::Refused {
                    reason: RegisterSessionRefusal::WorkspaceNotAllowed {},
                },
            ));
        }
        Ok(CreatorAdmission::Admitted(AdmittedCreator::Session(
            Box::new(live),
        )))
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
