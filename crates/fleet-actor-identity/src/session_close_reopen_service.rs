//! Authorize the same-Mac caller and apply a saved-state command in one loan.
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
use workspace_ids::CentralSessionId;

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
