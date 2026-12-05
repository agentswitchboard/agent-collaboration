//! Compose admitted direct sends with the owning mail store.
use crate::WorkspaceRuntime;
use central_storage::{BatchOutcome, StatementBatch, StoreFailure};
use fleet_mail::{
    AdmittedDirectSend, DirectSendLookup, DirectSendRequestKey, DirectSendResult,
    RetainedDirectSend, RetainedDirectSendRead,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use workspace_ids::{ActorIdentityId, WorkspaceBotId};
use workspace_model::{Identity, Timestamp, central_mail as mail};

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(crate) async fn execute_direct_send(
        &self,
        organization: &fleet_identity_protocol::OrganizationId,
        identity: Identity,
        checked: Option<crate::CheckedRequestSession>,
        request: mail::CentralMailRequest,
        now: Timestamp,
        digest: String,
    ) -> Result<mail::CentralMailResult, StoreFailure> {
        use mail::{
            CentralMailAnswer as Answer, CentralMailRefusal as Refusal, CentralMailResult as Reply,
        };
        let cutoff = fleet_runtime::workspace_request_log::strict_cutoff(now);
        let (existing_actor, confirmation) = match checked {
            Some(session) => (Some(session.actor), session.confirmation),
            None => (
                self.access()
                    .read_existing_identity_actor(&identity)
                    .await?,
                None,
            ),
        };
        let request_key = DirectSendRequestKey {
            request_id: request.request_id.clone(),
            digest,
            cutoff,
        };
        let retained = self
            .direct_messages
            .read_retained_send(DirectSendLookup {
                request: request_key.clone(),
                caller: existing_actor.clone(),
            })
            .await?;
        match retained {
            RetainedDirectSendRead::Missing => {}
            RetainedDirectSendRead::RequestIdReused => {
                return Ok(Reply::Refused(Refusal::Workspace(
                    workspace_model::RefusalReason::RequestIdReused,
                )));
            }
            RetainedDirectSendRead::Found(answer) => {
                let repair = self
                    .execution
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: confirmation.into_iter().collect(),
                        alarm: crate::engine::query_registry::alarm_update(),
                    })
                    .await;
                match repair {
                    Ok(BatchOutcome::Applied { .. }) => {}
                    Ok(_) => return Err(corrupt("runtime_request_log.alarm")),
                    Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                        return Ok(Reply::OutcomeUnknown);
                    }
                    Err(failure) => return Err(failure),
                }
                return Ok(match answer {
                    RetainedDirectSend::Queued { message_id } => {
                        Reply::Done(Answer::Queued { message_id })
                    }
                    RetainedDirectSend::RefusedUnknownTarget { target } => {
                        Reply::Refused(Refusal::UnknownSession { target })
                    }
                });
            }
        }
        if let Some(reason) = crate::central_mail_time::refusal(&request.operation, now) {
            return Ok(Reply::Refused(reason));
        }
        let mail::CentralMailOperation::SendMessage {
            to,
            body,
            delivery,
            reply_to,
            sent_at,
        } = request.operation
        else {
            return Err(corrupt("direct send operation"));
        };
        let target_central_session_id =
            match self.recipient_standing_held(organization, &to).await? {
                Ok(session_id) => Some(session_id),
                Err(reason) => return Ok(Reply::Refused(reason)),
            };
        if !crate::workspace_collaboration_checkpoints::admit_direct_send_held(
            self.execution.statement_host(),
            &identity,
            &to,
        )
        .await?
        {
            return Ok(Reply::Refused(Refusal::Workspace(
                workspace_model::RefusalReason::WorkspaceNotAllowed,
            )));
        }
        let caller = match existing_actor {
            Some(actor) => actor,
            None => self.access().resolve_identity(&identity).await?,
        };
        let result = self
            .direct_messages
            .apply_direct_send(AdmittedDirectSend {
                request: request_key,
                caller,
                send: mail::SendMessageRequest {
                    to,
                    body,
                    delivery,
                    reply_to,
                },
                target_central_session_id,
                sent_at,
                accepted_at: now,
                ids: self.execution.shared_ids(),
                confirmation,
            })
            .await;
        let answer = match result {
            Ok(DirectSendResult::Committed { message_id, ready }) => {
                (self.mail_delivery_ready)(ready);
                Reply::Done(Answer::Queued { message_id })
            }
            Ok(DirectSendResult::RetainedRefusal { target }) => {
                Reply::Refused(Refusal::UnknownSession { target })
            }
            Err(fleet_mail::DirectWriteFailure::Conflict) => Reply::Conflict,
            Err(fleet_mail::DirectWriteFailure::Read(
                fleet_mail::DirectReadFailure::Unavailable,
            )) => Reply::CentralUnavailable,
            Err(fleet_mail::DirectWriteFailure::AnswerLost) => Reply::OutcomeUnknown,
            Err(error) => return Err(error.into()),
        };
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(&request.request_id) {
            return Ok(Reply::OutcomeUnknown);
        }
        Ok(answer)
    }

    /// Production CP1 direct-send entry for a registered Workspace bot (`actor_workspace_bots`):
    /// holds the central turn, enforces `runtime_request_log` 24h idempotency/reuse, enforces live
    /// bot status, live recipient session home workspace, live recipient `login_machine_allowances`,
    /// and live bilateral `W <-> W2` authorization via `admit_workspace_bot_direct_send_to_session_held`,
    /// then enqueues the durable `mail_messages` row owned by the bot's `ActorIdentityId`.
    pub async fn send_direct_message_from_workspace_bot(
        &self,
        bot_id: &WorkspaceBotId,
        request: mail::CentralMailRequest,
    ) -> Result<mail::CentralMailResult, StoreFailure> {
        use mail::{
            CentralMailAnswer as Answer, CentralMailRefusal as Refusal, CentralMailResult as Reply,
        };
        let _turn = self.execution.take_central_turn().await;
        let now = self.execution.now()?;
        let digest = fleet_runtime::workspace_request_log::digest(&request.operation)?;
        let cutoff = fleet_runtime::workspace_request_log::strict_cutoff(now);
        let caller_actor: ActorIdentityId = bot_id
            .as_str()
            .parse()
            .map_err(|_| corrupt("actor_workspace_bots.bot_id"))?;
        let request_key = DirectSendRequestKey {
            request_id: request.request_id.clone(),
            digest,
            cutoff,
        };
        let retained = self
            .direct_messages
            .read_retained_send(DirectSendLookup {
                request: request_key.clone(),
                caller: Some(caller_actor.clone()),
            })
            .await?;
        match retained {
            RetainedDirectSendRead::Missing => {}
            RetainedDirectSendRead::RequestIdReused => {
                return Ok(Reply::Refused(Refusal::Workspace(
                    workspace_model::RefusalReason::RequestIdReused,
                )));
            }
            RetainedDirectSendRead::Found(answer) => {
                let repair = self
                    .execution
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: vec![],
                        alarm: crate::engine::query_registry::alarm_update(),
                    })
                    .await;
                match repair {
                    Ok(BatchOutcome::Applied { .. }) => {}
                    Ok(_) => return Err(corrupt("runtime_request_log.alarm")),
                    Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                        return Ok(Reply::OutcomeUnknown);
                    }
                    Err(failure) => return Err(failure),
                }
                return Ok(match answer {
                    RetainedDirectSend::Queued { message_id } => {
                        Reply::Done(Answer::Queued { message_id })
                    }
                    RetainedDirectSend::RefusedUnknownTarget { target } => {
                        Reply::Refused(Refusal::UnknownSession { target })
                    }
                });
            }
        }
        if let Some(reason) = crate::central_mail_time::refusal(&request.operation, now) {
            return Ok(Reply::Refused(reason));
        }
        let mail::CentralMailOperation::SendMessage {
            to,
            body,
            delivery,
            reply_to,
            sent_at,
        } = request.operation
        else {
            return Err(corrupt("direct send operation"));
        };
        let Some(admitted_bot) =
            crate::workspace_bot_boundary::admit_workspace_bot_direct_send_to_session_held(
                self.execution.statement_host(),
                bot_id,
                &to,
            )
            .await?
        else {
            return Ok(Reply::Refused(Refusal::Workspace(
                workspace_model::RefusalReason::WorkspaceNotAllowed,
            )));
        };
        let target_central_session_id = match self
            .recipient_standing_held(self.execution.organization(), &to)
            .await?
        {
            Ok(session_id) => Some(session_id),
            Err(_) => {
                return Ok(Reply::Refused(Refusal::Workspace(
                    workspace_model::RefusalReason::WorkspaceNotAllowed,
                )));
            }
        };
        let caller: ActorIdentityId = admitted_bot
            .bot_id()
            .as_str()
            .parse()
            .map_err(|_| corrupt("actor_workspace_bots.bot_id"))?;
        let result = self
            .direct_messages
            .apply_direct_send(AdmittedDirectSend {
                request: request_key,
                caller,
                send: mail::SendMessageRequest {
                    to,
                    body,
                    delivery,
                    reply_to,
                },
                target_central_session_id,
                sent_at,
                accepted_at: now,
                ids: self.execution.shared_ids(),
                confirmation: None,
            })
            .await;
        let answer = match result {
            Ok(DirectSendResult::Committed { message_id, ready }) => {
                (self.mail_delivery_ready)(ready);
                Reply::Done(Answer::Queued { message_id })
            }
            Ok(DirectSendResult::RetainedRefusal { target }) => {
                Reply::Refused(Refusal::UnknownSession { target })
            }
            Err(fleet_mail::DirectWriteFailure::Conflict) => Reply::Conflict,
            Err(fleet_mail::DirectWriteFailure::Read(
                fleet_mail::DirectReadFailure::Unavailable,
            )) => Reply::CentralUnavailable,
            Err(fleet_mail::DirectWriteFailure::AnswerLost) => Reply::OutcomeUnknown,
            Err(error) => return Err(error.into()),
        };
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(&request.request_id) {
            return Ok(Reply::OutcomeUnknown);
        }
        Ok(answer)
    }
}

/// Reads all queued mail/notice/wake messages addressed to `session_id` whose delivery window
/// is still open at `now`, packaged as post-commit push signals for `machine_id`.
pub async fn read_queued_session_mail_ready<T: fleet_lent_transaction::CentralTransaction>(
    tx: &mut T,
    machine_id: &workspace_ids::MachineId,
    session_id: &workspace_ids::CentralSessionId,
    now: central_engine_model::EngineTime,
) -> Result<Vec<fleet_contracts::MailDeliveryReady>, StoreFailure>
where
    <T::Database as sqlx_core::database::Database>::Arguments:
        sqlx_core::arguments::IntoArguments<T::Database>,
    String: sqlx_core::types::Type<T::Database>
        + for<'value> sqlx_core::encode::Encode<'value, T::Database>
        + for<'row> sqlx_core::decode::Decode<'row, T::Database>,
    Option<String>: sqlx_core::types::Type<T::Database>
        + for<'row> sqlx_core::decode::Decode<'row, T::Database>,
    for<'row> &'row str:
        sqlx_core::column::ColumnIndex<<T::Database as sqlx_core::database::Database>::Row>,
{
    let ids = fleet_mail::read_queued_session_message_ids(tx, session_id, now)
        .await
        .map_err(StoreFailure::from)?;
    Ok(ids
        .into_iter()
        .map(|message_id| fleet_contracts::MailDeliveryReady {
            machine_id: machine_id.clone(),
            message_id,
        })
        .collect())
}
