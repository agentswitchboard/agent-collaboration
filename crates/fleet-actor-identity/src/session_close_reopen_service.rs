//! Authorize the caller and apply a saved-state command in one loan.
use super::{SessionCallOutcome, SessionLookupScope, SessionService, SessionServiceError};
use crate::{SessionCloseAuthority, SessionEvent, SessionReceipt, SessionState};
use central_engine_model::Context;
use fleet_identity_protocol::{
    AttachmentGeneration, CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget,
    ClosedMachineSessions, ClosedMachineSessionsPage, ClosedSessionsCursor, ReopenFleetSession,
    ReopenFleetSessionReply, ReopenSessionTarget, SessionCloseCaller,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{CentralSessionId, PersonId, SessionRef, WorkspaceId};
use workspace_model::workspace_membership::{MembershipGeneration, WorkspacePermission};

enum ControlTarget {
    Revoked,
    NotAuthorized,
    Missing,
    Ready(Box<SessionState>),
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
    /// The caller has a live proof on its own link. Only its own starts can be controlled.
    pub async fn control_remote_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        caller_id: &CentralSessionId,
        presented: &fleet_identity_protocol::PresentedSessionSecret,
        target: &workspace_ids::SessionRef,
        action: crate::RemoteControlAction,
        context: &mut Context<'_>,
    ) -> Result<crate::RemoteControlDecision, SessionServiceError> {
        use crate::RemoteControlDecision as Decision;
        let Ok(live) = self
            .checked_session(connection, caller_id, presented, None)
            .await?
        else {
            return Ok(Decision::NotAuthorized);
        };
        let prior = self
            .repository
            .by_address(&target.machine_id, &target.session_id)
            .await?;
        let enrollment_end = self.enrollment_end_of(&prior).await?;
        let effective = prior.read_at(enrollment_end);
        let Some(session) = effective.session() else {
            return Ok(Decision::NotFound);
        };
        if session.launch.workspace_id != live.launch.workspace_id {
            return Ok(Decision::CrossWorkspaceDenied);
        }
        let authority = SessionCloseAuthority::Session {
            actor_id: caller_id.clone(),
        };
        if !authority.permits(&session.launch.creator) || !self.may_use_workspace(session).await? {
            return Ok(Decision::NotAuthorized);
        }
        if matches!(effective, SessionState::Detached { .. }) {
            return Ok(Decision::NotFound);
        }
        if matches!(effective, SessionState::Ended { .. }) {
            return Ok(Decision::SessionEnded);
        }
        let enrollment_id = session.attachment.enrollment_id.clone();
        self.confirm_secret(live, context).await?;
        self.save_control(prior, enrollment_end, enrollment_id, action, context)
            .await
    }

    /// The signed-in person must still have the same membership that admitted
    /// the request. A moved attachment or different workspace cannot be substituted.
    pub async fn control_person_session(
        &mut self,
        person: &PersonId,
        membership: (&WorkspaceId, MembershipGeneration),
        target: (&SessionRef, &CentralSessionId, AttachmentGeneration),
        action: crate::RemoteControlAction,
        context: &mut Context<'_>,
    ) -> Result<crate::RemoteControlDecision, SessionServiceError> {
        use crate::RemoteControlDecision as Decision;
        let (workspace, generation) = membership;
        let (address, session_id, attachment) = target;
        let Some(member) = self.repository.active_membership(workspace, person).await? else {
            return Ok(Decision::NotAuthorized);
        };
        let permissions = member.role.permissions();
        if member.generation != generation
            || !permissions.contains(WorkspacePermission::ReadSessions)
            || !permissions.contains(WorkspacePermission::DriveSessions)
            || fleet_machine_login::read_session_workspace_standing(
                self.repository.tx,
                &address.machine_id,
                workspace,
            )
            .await?
                != fleet_machine_login::SessionWorkspaceStanding::Allowed
        {
            return Ok(Decision::NotAuthorized);
        }
        let prior = self
            .repository
            .by_address(&address.machine_id, &address.session_id)
            .await?;
        let enrollment_end = self.enrollment_end_of(&prior).await?;
        let effective = prior.read_at(enrollment_end);
        let Some(session) = effective.session() else {
            return Ok(Decision::NotFound);
        };
        let authority = SessionCloseAuthority::Person {
            person_id: person.clone(),
        };
        if !authority.permits(&session.launch.creator) {
            return Ok(Decision::NotAuthorized);
        }
        // A session in another workspace is indistinguishable from a missing target.
        if &session.launch.workspace_id != workspace
            || &session.launch.session_id != session_id
            || session.attachment.generation != attachment
            || matches!(effective, SessionState::Detached { .. })
        {
            return Ok(Decision::NotFound);
        }
        if matches!(effective, SessionState::Ended { .. }) {
            return Ok(Decision::SessionEnded);
        }
        self.save_control(
            prior,
            enrollment_end,
            session.attachment.enrollment_id.clone(),
            action,
            context,
        )
        .await
    }

    async fn save_control(
        &mut self,
        prior: SessionState,
        enrollment_end: Option<central_engine_model::EngineTime>,
        enrollment_id: fleet_identity_protocol::EnrollmentId,
        action: crate::RemoteControlAction,
        context: &mut Context<'_>,
    ) -> Result<crate::RemoteControlDecision, SessionServiceError> {
        use crate::{RemoteControlAction, RemoteControlDecision as Decision};
        let event = match action {
            RemoteControlAction::Close => SessionEvent::Close,
            RemoteControlAction::Reopen => SessionEvent::Reopen,
        };
        let (session_id, closed_at) =
            match self.apply(prior, event, enrollment_end, context).await? {
                SessionReceipt::Close(
                    CloseFleetSessionReply::Closed {
                        central_session_id,
                        closed_at,
                        ..
                    }
                    | CloseFleetSessionReply::AlreadyClosed {
                        central_session_id,
                        closed_at,
                        ..
                    },
                ) => (central_session_id, Some(closed_at)),
                SessionReceipt::Reopen(
                    ReopenFleetSessionReply::Reopened {
                        central_session_id, ..
                    }
                    | ReopenFleetSessionReply::AlreadyOpen {
                        central_session_id, ..
                    },
                ) => (central_session_id, None),
                _ => return Err(corrupt("actor_machine_sessions.control_receipt").into()),
            };
        Ok(Decision::Saved {
            session_id,
            enrollment_id,
            closed_at,
        })
    }

    async fn control_target(
        &mut self,
        connection: &ValidatedMachineConnection,
        target: &CentralSessionId,
        generation: AttachmentGeneration,
        caller: SessionCloseCaller,
        context: &mut Context<'_>,
    ) -> Result<ControlTarget, SessionServiceError> {
        let scope = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if self.repository.tx.organization_id() != connection.organization_id()
            || !self.is_current(&scope).await?
        {
            return Ok(ControlTarget::Revoked);
        }
        let (authority, confirmation) = match caller {
            SessionCloseCaller::RouterOperator {} => (SessionCloseAuthority::RouterOperator, None),
            SessionCloseCaller::Session {
                session_id,
                presented,
            } => {
                let Ok(live) = self
                    .check_session_proof(&scope, &session_id, &presented, None)
                    .await?
                else {
                    return Ok(ControlTarget::NotAuthorized);
                };
                (
                    SessionCloseAuthority::Session {
                        actor_id: session_id,
                    },
                    Some(live),
                )
            }
        };
        let state = self
            .repository
            .in_enrollment(&scope.machine_id, &scope.enrollment_id, target)
            .await?;
        let Some(session) = state.session() else {
            return Ok(ControlTarget::Missing);
        };
        if session.attachment.generation != generation
            || matches!(state, SessionState::Detached { .. })
        {
            return Ok(ControlTarget::Missing);
        }
        if !authority.permits(&session.launch.creator) || !self.may_use_workspace(session).await? {
            return Ok(ControlTarget::NotAuthorized);
        }
        if let Some(live) = confirmation {
            self.confirm_secret(live, context).await?;
        }
        Ok(ControlTarget::Ready(Box::new(state)))
    }

    pub async fn close_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: CloseFleetSession,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<CloseFleetSessionReply>, SessionServiceError> {
        use CloseFleetSessionReply as Reply;
        let CloseSessionTarget::CentralId {
            session_id,
            attachment_generation,
        } = request.target;
        let reply = match self
            .control_target(
                connection,
                &session_id,
                attachment_generation,
                request.caller,
                context,
            )
            .await?
        {
            ControlTarget::Revoked => return Ok(SessionCallOutcome::Revoked),
            ControlTarget::Missing => Reply::NoSuchSession {},
            ControlTarget::NotAuthorized => Reply::NotAuthorized {},
            ControlTarget::Ready(state) => {
                let SessionReceipt::Close(reply) = self
                    .apply(*state, SessionEvent::Close, None, context)
                    .await?
                else {
                    return Err(corrupt("actor_machine_sessions.control_receipt").into());
                };
                reply
            }
        };
        Ok(SessionCallOutcome::Answered(reply))
    }

    pub async fn reopen_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: ReopenFleetSession,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<ReopenFleetSessionReply>, SessionServiceError> {
        use ReopenFleetSessionReply as Reply;
        let ReopenSessionTarget::CentralId {
            session_id,
            attachment_generation,
        } = request.target;
        let reply = match self
            .control_target(
                connection,
                &session_id,
                attachment_generation,
                request.caller,
                context,
            )
            .await?
        {
            ControlTarget::Revoked => return Ok(SessionCallOutcome::Revoked),
            ControlTarget::Missing => Reply::NoSuchSession {},
            ControlTarget::NotAuthorized => Reply::NotAuthorized {},
            ControlTarget::Ready(state) => {
                let SessionReceipt::Reopen(reply) = self
                    .apply(*state, SessionEvent::Reopen, None, context)
                    .await?
                else {
                    return Err(corrupt("actor_machine_sessions.control_receipt").into());
                };
                reply
            }
        };
        Ok(SessionCallOutcome::Answered(reply))
    }

    pub async fn list_closed_machine_sessions(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: ClosedMachineSessions,
        budget_bytes: usize,
    ) -> Result<SessionCallOutcome<ClosedMachineSessionsPage>, SessionServiceError> {
        let scope = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if self.repository.tx.organization_id() != connection.organization_id()
            || !self.is_current(&scope).await?
        {
            return Ok(SessionCallOutcome::Revoked);
        }
        let rows = self
            .repository
            .closed_sessions(&scope.machine_id, &request)
            .await?;
        let mut sessions = Vec::new();
        let mut used = 256_usize;
        let mut next = None;
        for row in rows {
            let size = serde_json::to_vec(&row)
                .map_err(|_| corrupt("closed session page"))?
                .len()
                + 1;
            if sessions.len() == usize::from(request.limit.get())
                || used.saturating_add(size) > budget_bytes
            {
                let last: &fleet_identity_protocol::ClosedMachineSession = sessions
                    .last()
                    .ok_or_else(|| corrupt("closed session page budget"))?;
                next = Some(ClosedSessionsCursor {
                    central_session_id: last.central_session_id.clone(),
                    closed_at: last.closed_at.clone(),
                });
                break;
            }
            used += size;
            sessions.push(row);
        }
        Ok(SessionCallOutcome::Answered(ClosedMachineSessionsPage {
            sessions,
            next,
        }))
    }
}
