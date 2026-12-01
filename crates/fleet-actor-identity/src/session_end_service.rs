//! End one session by its central id or address, and answer which of the
//! machine's sessions central has ended since a time (R2, R15, D103 B).
use super::{
    AppliedSessionEnd, SessionCallOutcome, SessionLookupScope, SessionService, SessionServiceError,
};
use crate::session_machine::settlement;
use crate::{SessionEvent, SessionReceipt, SessionState};
use central_engine_model::Context;
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSession, EndedSessionsCursor,
    EndedSessionsPage, EndedSessionsSince,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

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
    pub async fn end(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: EndFleetSession,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<EndFleetSessionReply>, SessionServiceError> {
        Ok(
            match self.end_with_fact(connection, request, context).await? {
                SessionCallOutcome::Answered(end) => SessionCallOutcome::Answered(end.reply),
                SessionCallOutcome::Revoked => SessionCallOutcome::Revoked,
            },
        )
    }

    /// The machine's own session only: an address or central id of another
    /// machine reads as a session that does not exist, and nothing is written.
    pub async fn end_with_fact(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: EndFleetSession,
        context: &mut Context<'_>,
    ) -> Result<SessionCallOutcome<AppliedSessionEnd>, SessionServiceError> {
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
        let prior = match request.target {
            EndSessionTarget::CentralId { session_id } => {
                self.repository
                    .by_id(&caller.machine_id, &session_id)
                    .await?
            }
            EndSessionTarget::Address { agent_session_id } => {
                self.repository
                    .by_address(&caller.machine_id, &agent_session_id)
                    .await?
            }
        };
        let historical = self.historical_end(caller, &prior).await?;
        let newly_ending = match prior.read_at(historical) {
            SessionState::Active(session) => Some(session.launch.session_id),
            SessionState::Missing | SessionState::Ended { .. } => None,
        };
        let receipt = self
            .apply(
                prior,
                SessionEvent::End {
                    cause: request.cause,
                },
                historical,
                context,
            )
            .await?;
        let SessionReceipt::End(reply) = receipt else {
            return Err(corrupt("actor_machine_sessions.end_receipt").into());
        };
        let ended_session =
            newly_ending.filter(|_| matches!(reply, EndFleetSessionReply::Settled { .. }));
        Ok(SessionCallOutcome::Answered(AppliedSessionEnd {
            reply,
            ended_session,
        }))
    }

    /// One page of the machine's stored endings, oldest first (R15).
    pub async fn ended_sessions_since(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: EndedSessionsSince,
    ) -> Result<SessionCallOutcome<EndedSessionsPage>, SessionServiceError> {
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
        let page_len = usize::from(request.limit.get());
        let mut endings = self
            .repository
            .ended_since(
                &caller.machine_id,
                &request.since,
                request.after.as_ref(),
                i64::from(request.limit.get()) + 1,
            )
            .await?;
        let more = endings.len() > page_len;
        endings.truncate(page_len);
        let sessions = endings
            .into_iter()
            .map(|ending| {
                Ok(EndedSession {
                    central_session_id: ending.session_id,
                    agent_session_id: ending.agent_session_id,
                    settlement: settlement(ending.cause, ending.at)
                        .map_err(SessionServiceError::Machine)?,
                })
            })
            .collect::<Result<Vec<_>, SessionServiceError>>()?;
        let next = match sessions.last() {
            Some(last) if more => {
                let fleet_identity_protocol::SessionSettlement::Ended { time, .. } =
                    &last.settlement;
                Some(EndedSessionsCursor {
                    since: time.clone(),
                    after: last.central_session_id.clone(),
                })
            }
            Some(_) | None => None,
        };
        Ok(SessionCallOutcome::Answered(EndedSessionsPage {
            sessions,
            next,
        }))
    }
}
