//! A Router's ordered update of one of its sessions' titles (R57).
//!
//! The session must be on the calling machine's current enrollment at the
//! update's attachment generation. An update numbered at or before the stored
//! title changes nothing and answers the stored number, so a delayed or
//! reordered older title never replaces a newer one, and a Router that lost
//! its count after a restart learns where to continue.
use super::{SessionCallOutcome, SessionLookupScope, SessionService, SessionServiceError};
use crate::SessionState;
use central_engine_model::EngineTime;
use fleet_identity_protocol::{UpdateSessionTitle, UpdateSessionTitleReply};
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
    pub async fn promote_ephemeral_session(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: fleet_identity_protocol::PromoteEphemeralSession,
        now: EngineTime,
    ) -> Result<
        SessionCallOutcome<fleet_identity_protocol::PromoteEphemeralSessionReply>,
        SessionServiceError,
    > {
        use fleet_identity_protocol::PromoteEphemeralSessionReply as Reply;
        let caller = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if self.repository.tx.organization_id() != connection.organization_id()
            || !self.is_current(&caller).await?
        {
            return Ok(SessionCallOutcome::Revoked);
        }
        let stored = self
            .repository
            .by_id(&caller.machine_id, &request.session_id)
            .await?;
        let end = self.enrollment_end_of(&stored).await?;
        let SessionState::Active(live) = stored.read_at(end) else {
            return Ok(SessionCallOutcome::Answered(Reply::NotFound {}));
        };
        if live.attachment.enrollment_id != caller.enrollment_id
            || live.attachment.generation != request.attachment_generation
            || live.attachment.agent_session_id != request.agent_session_id
            || !self.may_use_workspace(&live).await?
        {
            return Ok(SessionCallOutcome::Answered(Reply::NotPermitted {}));
        }
        let changed = self
            .repository
            .promote_side_session(connection, &request, now)
            .await?;
        Ok(SessionCallOutcome::Answered(if changed {
            Reply::Promoted {}
        } else {
            Reply::AlreadyPromoted {}
        }))
    }

    /// The machine's own session only: a session attached to another machine
    /// reads as one that does not exist, and nothing is written.
    pub async fn update_title(
        &mut self,
        connection: &ValidatedMachineConnection,
        request: UpdateSessionTitle,
        now: EngineTime,
    ) -> Result<SessionCallOutcome<UpdateSessionTitleReply>, SessionServiceError> {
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
        let stored = self
            .repository
            .by_id(&caller.machine_id, &request.session_id)
            .await?;
        let enrollment_end = self.enrollment_end_of(&stored).await?;
        let live = match stored.read_at(enrollment_end) {
            SessionState::Missing => return answer(UpdateSessionTitleReply::NoSuchSession {}),
            SessionState::Closed { .. }
            | SessionState::Detached { .. }
            | SessionState::Ended { .. } => {
                return answer(UpdateSessionTitleReply::SessionEnded {});
            }
            SessionState::Active(live) => live,
        };
        if live.attachment.enrollment_id != caller.enrollment_id
            || live.attachment.generation != request.attachment_generation
        {
            return answer(UpdateSessionTitleReply::AttachmentSuperseded {});
        }
        let current = self
            .repository
            .session_title(&request.session_id)
            .await?
            .ok_or_else(|| corrupt("actor_machine_sessions.title_seq"))?
            .title_seq;
        if request.title_seq <= current {
            return answer(UpdateSessionTitleReply::StaleTitleSeq {
                current_title_seq: current,
            });
        }
        self.repository
            .update_title(connection, &request, now)
            .await?;
        answer(UpdateSessionTitleReply::Applied {
            title_seq: request.title_seq,
        })
    }
}
