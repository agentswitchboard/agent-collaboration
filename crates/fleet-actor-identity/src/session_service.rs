//! The applying boundary for the organization's session commands.
use central_engine_model::{Context, EngineTime, Machine, TransitionError, supported_time};
use central_storage::{GuardedStatement, StoreFailure};
use fleet_identity_protocol::{
    EnrollmentId, PresentedSessionSecret, SessionKind, SessionProofRefusal, SessionSecret,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{
    SessionEnrollmentStatus, SessionWorkspaceStanding, link_authority::ValidatedMachineConnection,
    read_session_enrollment, read_session_workspace_standing,
};
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, MachineId, SessionRef};

use crate::session_repository::SessionRepository;
use crate::{
    AuthenticatedSession, RegisteredSession, ScopedSession, SecretBindingState, SessionApply,
    SessionEvent, SessionLifecycle, SessionMachineRefusal, SessionReceipt, SessionState,
};

/// Lookup keys for trusted facts reads.
pub struct SessionLookupScope {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
}

/// A rejection at link authority carries no session information.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionCallOutcome<Reply> {
    Answered(Reply),
    Revoked,
}

/// An end's reply with the session it newly settled, if it did.
pub struct AppliedSessionEnd {
    pub reply: fleet_identity_protocol::EndFleetSessionReply,
    pub ended_session: Option<CentralSessionId>,
}

pub struct LinkSessionPlan {
    pub session: AuthenticatedSession,
    pub confirmation: Option<GuardedStatement>,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionServiceError {
    #[error(transparent)]
    Store(#[from] StoreFailure),
    #[error("the session time is outside the supported range")]
    TimeOutOfRange,
    #[error("the supplied session ID source returned an invalid UUIDv7")]
    InvalidSessionId,
    #[error("the session secret source is unavailable")]
    SecretUnavailable,
    #[error("the session transition refused the applying facts")]
    Machine(TransitionError<SessionMachineRefusal>),
}

/// Supplied by the applying owner from its secure random source.
pub trait SessionSecretSource {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError>;
}

/// A host owns the transaction and commits only an Ok result.
pub struct SessionService<'a, Transaction> {
    repository: SessionRepository<'a, Transaction>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LiveSessionFacts {
    Owner,
    Delegate { parent: ScopedSession },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionAvailability {
    Unavailable,
    Live(LiveSessionFacts),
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
    pub fn in_transaction(transaction: &mut Transaction) -> SessionService<'_, Transaction> {
        SessionService {
            repository: SessionRepository { tx: transaction },
        }
    }

    pub async fn session_facts(
        &mut self,
        caller: &SessionLookupScope,
        session: &CentralSessionId,
    ) -> Result<SessionAvailability, StoreFailure> {
        let Some(live) = self.live_session(caller, session).await? else {
            return Ok(SessionAvailability::Unavailable);
        };
        match live.launch.kind {
            SessionKind::Ordinary {} => Ok(SessionAvailability::Live(LiveSessionFacts::Owner)),
            SessionKind::Delegate { parent } => {
                let (machine_id, enrollment_id) = self
                    .repository
                    .ordinary_parent(session, &parent, &caller.machine_id, &caller.enrollment_id)
                    .await?
                    .ok_or_else(|| corrupt("actor_delegates.parent_session_id"))?;
                Ok(SessionAvailability::Live(LiveSessionFacts::Delegate {
                    parent: ScopedSession {
                        session_id: parent,
                        machine_id,
                        enrollment_id,
                    },
                }))
            }
        }
    }

    /// An active session of the caller's current enrollment whose machine may
    /// still use the session's workspace (R48).
    pub(crate) async fn live_session(
        &mut self,
        caller: &SessionLookupScope,
        session: &CentralSessionId,
    ) -> Result<Option<RegisteredSession>, StoreFailure> {
        let SessionState::Active(live) = self
            .repository
            .in_enrollment(&caller.machine_id, &caller.enrollment_id, session)
            .await?
        else {
            return Ok(None);
        };
        if !self.is_current(caller).await? || !self.may_use_workspace(&live).await? {
            return Ok(None);
        }
        Ok(Some(live))
    }

    pub async fn session_is_live(
        &mut self,
        caller: &SessionLookupScope,
        session_id: &CentralSessionId,
    ) -> Result<bool, StoreFailure> {
        Ok(self.live_session(caller, session_id).await?.is_some())
    }

    /// The immutable workspace of an active Session in this current enrollment.
    pub async fn live_session_workspace(
        &mut self,
        caller: &SessionLookupScope,
        session_id: &CentralSessionId,
    ) -> Result<Option<workspace_ids::WorkspaceId>, StoreFailure> {
        Ok(self
            .live_session(caller, session_id)
            .await?
            .map(|session| session.launch.workspace_id))
    }

    /// One stored fact from the organization loan, without the creation-path depth rule.
    pub async fn approval_chain_fact(
        &mut self,
        session_id: &CentralSessionId,
    ) -> Result<crate::ApprovalChainSession, crate::ApprovalChainFailure> {
        crate::ApprovalChainSession::from_state(
            self.repository.for_approval_chain(session_id).await?,
        )
    }

    /// Check the presented secret for a live session of the connection's
    /// enrollment. The first admitted check confirms the secret in this same
    /// transaction, so no crash-recovery register can replace it afterwards
    /// (F9); a confirmation that finds the row changed fails the transaction.
    pub async fn authenticate_live_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        context: &mut Context<'_>,
    ) -> Result<Option<AuthenticatedSession>, StoreFailure> {
        Ok(self
            .authenticate_session(connection, session_id, presented, None, context)
            .await?
            .ok())
    }

    /// Authenticate and confirm inside a loan that already owns the operation's
    /// admission. Ordinary request planning uses `plan_link_session`.
    pub async fn authenticate_link_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: &SessionRef,
        context: &mut Context<'_>,
    ) -> Result<Result<AuthenticatedSession, SessionProofRefusal>, StoreFailure> {
        self.authenticate_session(connection, session_id, presented, Some(address), context)
            .await
    }

    /// Read the caller binding and prepare the guarded F9 write for the transaction
    /// that admits the operation. Checking proof does not commit that write.
    pub async fn plan_link_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: &SessionRef,
        now: EngineTime,
    ) -> Result<Result<LinkSessionPlan, SessionProofRefusal>, StoreFailure> {
        self.plan_session(connection, session_id, presented, Some(address), now)
            .await
    }

    /// A typed call supplies only the ID and proof. Its caller address comes from the binding.
    pub async fn plan_typed_link_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        now: EngineTime,
    ) -> Result<Result<LinkSessionPlan, SessionProofRefusal>, StoreFailure> {
        self.plan_session(connection, session_id, presented, None, now)
            .await
    }

    async fn plan_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: Option<&SessionRef>,
        now: EngineTime,
    ) -> Result<Result<LinkSessionPlan, SessionProofRefusal>, StoreFailure> {
        let live = match self
            .checked_session(connection, session_id, presented, address)
            .await?
        {
            Ok(live) => live,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let confirmation = (live.binding == SecretBindingState::Unconfirmed)
            .then(|| crate::session_repository::plan_secret_confirmation(&live, now));
        Ok(Ok(LinkSessionPlan {
            session: AuthenticatedSession::from_checked_connection(
                connection,
                session_id.clone(),
                live.launch.address(),
            ),
            confirmation,
        }))
    }

    async fn authenticate_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: Option<&SessionRef>,
        context: &mut Context<'_>,
    ) -> Result<Result<AuthenticatedSession, SessionProofRefusal>, StoreFailure> {
        let live = match self
            .checked_session(connection, session_id, presented, address)
            .await?
        {
            Ok(live) => live,
            Err(reason) => return Ok(Err(reason)),
        };
        let address = live.launch.address();
        self.confirm_secret(live, context).await?;
        Ok(Ok(AuthenticatedSession::from_checked_connection(
            connection,
            session_id.clone(),
            address,
        )))
    }

    async fn checked_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: Option<&SessionRef>,
    ) -> Result<Result<RegisteredSession, SessionProofRefusal>, StoreFailure> {
        if self.repository.tx.organization_id() != connection.organization_id() {
            return Ok(Err(match presented {
                PresentedSessionSecret::Nothing {} => SessionProofRefusal::NoSecret,
                PresentedSessionSecret::Secret { .. } => SessionProofRefusal::NoSuchSession,
            }));
        }
        let caller = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        self.check_session_proof(&caller, session_id, presented, address)
            .await
    }

    /// Read the R5 decision. The calling operation owns when to confirm F9.
    async fn check_session_proof(
        &mut self,
        caller: &SessionLookupScope,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        address: Option<&SessionRef>,
    ) -> Result<Result<RegisteredSession, SessionProofRefusal>, StoreFailure> {
        let PresentedSessionSecret::Secret { secret } = presented else {
            return Ok(Err(SessionProofRefusal::NoSecret));
        };
        let state = self
            .repository
            .by_id(&caller.machine_id, session_id)
            .await?;
        if address.is_some_and(|claimed| {
            state
                .session()
                .is_none_or(|session| &session.launch.address() != claimed)
        }) {
            return Ok(Err(SessionProofRefusal::NoSuchSession));
        }
        let enrollment_end = self.enrollment_end_of(&state).await?;
        let live = match state.read_at(enrollment_end) {
            SessionState::Missing => return Ok(Err(SessionProofRefusal::NoSuchSession)),
            SessionState::Ended { .. } => return Ok(Err(SessionProofRefusal::SessionEnded)),
            SessionState::Active(live) => live,
        };
        if live.launch.enrollment_id != caller.enrollment_id {
            return Ok(Err(SessionProofRefusal::SessionEnded));
        }
        if !live.secret_hash.matches(secret) {
            return Ok(Err(SessionProofRefusal::WrongSecret));
        }
        if !self.may_use_workspace(&live).await? {
            return Ok(Err(SessionProofRefusal::WorkspaceNotAllowed));
        }
        Ok(Ok(live))
    }

    /// Make an admitted session's secret confirmed, once (F9).
    pub(crate) async fn confirm_secret(
        &mut self,
        live: RegisteredSession,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        if live.binding == SecretBindingState::Confirmed {
            return Ok(());
        }
        match self
            .apply(
                SessionState::Active(live),
                SessionEvent::ConfirmSecret,
                None,
                context,
            )
            .await
        {
            Ok(SessionReceipt::SecretConfirmed) => Ok(()),
            Ok(_) => Err(corrupt("actor_machine_sessions.confirm_receipt")),
            Err(SessionServiceError::Store(failure)) => Err(failure),
            Err(_) => Err(corrupt("actor_machine_sessions.secret_binding_state")),
        }
    }

    /// Store, in the transaction that ended the enrollment, the ending of each
    /// of its still-active sessions as the machine's revocation, at the
    /// enrollment's stored ending time (never before a session's registration).
    /// Point reads already project these sessions ended at that same time;
    /// storing it lets ended-since pages list them at once (R15).
    pub async fn settle_ended_enrollment(
        &mut self,
        machine: &MachineId,
        enrollment: &EnrollmentId,
    ) -> Result<(), StoreFailure> {
        let SessionEnrollmentStatus::Ended { at_millis } =
            read_session_enrollment(self.repository.tx, machine, enrollment).await?
        else {
            return Err(corrupt("login_machine_approvals.ended_at"));
        };
        let ended = format_utc_millis(ended_at(at_millis)?);
        self.repository
            .settle_enrollment(machine, enrollment, ended)
            .await
    }

    pub(crate) async fn apply(
        &mut self,
        prior: SessionState,
        event: SessionEvent,
        enrollment_ended_at: Option<EngineTime>,
        context: &mut Context<'_>,
    ) -> Result<SessionReceipt, SessionServiceError> {
        let (next, mut receipts) = SessionLifecycle::transition(
            &prior,
            SessionApply {
                event,
                enrollment_ended_at,
            },
            context,
        )
        .map_err(SessionServiceError::Machine)?;
        let receipt = receipts
            .pop()
            .filter(|_| receipts.is_empty())
            .ok_or_else(|| corrupt("actor_machine_sessions.receipt"))?;
        self.repository.persist(&prior, &next, context.now).await?;
        Ok(receipt)
    }

    pub(crate) async fn is_current(
        &mut self,
        caller: &SessionLookupScope,
    ) -> Result<bool, StoreFailure> {
        Ok(read_session_enrollment(
            self.repository.tx,
            &caller.machine_id,
            &caller.enrollment_id,
        )
        .await?
            == SessionEnrollmentStatus::Current)
    }

    /// Whether the session's machine may use its workspace now. A withdrawn
    /// allowance refuses the session at once (R48, D85).
    pub(crate) async fn may_use_workspace(
        &mut self,
        session: &RegisteredSession,
    ) -> Result<bool, StoreFailure> {
        Ok(read_session_workspace_standing(
            self.repository.tx,
            &session.launch.machine_id,
            &session.launch.workspace_id,
        )
        .await?
            == SessionWorkspaceStanding::Allowed)
    }

    /// When a session of an earlier enrollment of the caller's machine ended
    /// by that enrollment's end; `None` for the caller's own enrollment and
    /// for a session already ended.
    pub(crate) async fn historical_end(
        &mut self,
        caller: &SessionLookupScope,
        state: &SessionState,
    ) -> Result<Option<EngineTime>, StoreFailure> {
        let SessionState::Active(session) = state else {
            return Ok(None);
        };
        if session.launch.enrollment_id == caller.enrollment_id {
            return Ok(None);
        }
        match read_session_enrollment(
            self.repository.tx,
            &caller.machine_id,
            &session.launch.enrollment_id,
        )
        .await?
        {
            SessionEnrollmentStatus::Ended { at_millis } => ended_at(at_millis).map(Some),
            SessionEnrollmentStatus::Current | SessionEnrollmentStatus::Unavailable => {
                Err(corrupt("actor_machine_sessions.enrollment_id"))
            }
        }
    }
}

pub(crate) fn ended_at(at_millis: i64) -> Result<EngineTime, StoreFailure> {
    EngineTime::from_timestamp_millis(at_millis)
        .filter(|time| supported_time(*time))
        .ok_or_else(|| corrupt("actor_machine_sessions.enrollment_end"))
}

#[path = "session_end_service.rs"]
mod session_end_service;
#[path = "session_read_and_revoke_service.rs"]
mod session_read_and_revoke_service;
#[path = "session_register_service.rs"]
mod session_register_service;
