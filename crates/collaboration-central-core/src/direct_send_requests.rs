//! Compose admitted direct sends with the owning mail store.
use crate::WorkspaceRuntime;
use central_link_protocol::person_link_rpc::{
    PersonDirectNudgeRefusalReason, PersonDirectNudgeReply, SendPersonDirectNudge,
};
use central_storage::{BatchOutcome, StatementBatch, StoreFailure};
use fleet_mail::{
    AdmittedDirectSend, DirectSendLookup, DirectSendRequestKey, DirectSendResult,
    RetainedDirectSend, RetainedDirectSendRead,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use workspace_ids::{ActorIdentityId, PersonId, SessionRef, WorkspaceBotId};
use workspace_model::{Identity, Timestamp, central_mail as mail};
use workspace_rules::person_direct_send_rules::PersonDirectSendDecision;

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
            Err(reason @ Refusal::RecipientSessionClosed { .. }) => {
                return Ok(Reply::Refused(reason));
            }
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

    /// Production CP1 direct-send entry for a signed-in person's private nudge
    /// (`workspaces-boards-and-nudge/DEL-BN-1`, R1, R2). The caller holds the
    /// central turn and has checked the person's link floors. Checks the
    /// person's live `useBoard` first, then enforces the 24h
    /// `runtime_request_log` idempotency on `operationId`, then the session's
    /// home workspace and its machine's live allowance via
    /// `admit_person_direct_send_to_session_held`, mints the person's
    /// canonical actor with `floor_guards` on a first write, and enqueues one
    /// durable `mail_messages` row whose sender is that actor. It writes no
    /// Board post.
    pub(crate) async fn send_direct_message_from_person_held(
        &self,
        person: &PersonId,
        nudge: SendPersonDirectNudge,
        floor_guards: Vec<central_storage::GuardedStatement>,
    ) -> Result<PersonDirectNudgeReply, StoreFailure> {
        use PersonDirectNudgeRefusalReason as Refusal;
        let refused = |reason| Ok(PersonDirectNudgeReply::Refused { reason });
        // Live `useBoard` precedes every replay, like a post's membership gate:
        // a person who left the workspace gets `notPermitted` for a retry too,
        // and nothing is written (R1).
        let sender_uses_board = crate::person_direct_send_boundary::person_uses_board_held(
            self.execution.statement_host(),
            self.execution.organization().as_str(),
            person,
            &nudge.workspace_id,
        )
        .await?;
        if !sender_uses_board {
            return refused(Refusal::NotPermitted {});
        }
        let now = self.execution.now()?;
        let target = SessionRef {
            machine_id: nudge.target_machine_id,
            session_id: nudge.target_session_id,
        };
        // A retry carries the same workspace, target and body; Central's own
        // acceptance time never enters the digest.
        let digest = fleet_runtime::workspace_request_log::digest(&serde_json::json!({
            "personDirectNudge": {
                "workspaceId": nudge.workspace_id,
                "to": target,
                "body": nudge.body,
            }
        }))?;
        let request_key = DirectSendRequestKey {
            request_id: nudge.operation_id.clone(),
            digest,
            cutoff: fleet_runtime::workspace_request_log::strict_cutoff(now),
        };
        let existing_actor = self
            .access()
            .read_existing_identity_actor(&Identity::Person {
                person_id: person.clone(),
            })
            .await?;
        match self
            .direct_messages
            .read_retained_send(DirectSendLookup {
                request: request_key.clone(),
                caller: existing_actor,
            })
            .await?
        {
            RetainedDirectSendRead::Missing => {}
            RetainedDirectSendRead::RequestIdReused => {
                return refused(Refusal::RequestIdReused {});
            }
            RetainedDirectSendRead::Found(answer) => {
                crate::central_statement_values::applied(
                    self.execution
                        .statement_host()
                        .run_batch(StatementBatch {
                            statements: vec![],
                            alarm: crate::engine::query_registry::alarm_update(),
                        })
                        .await?,
                )?;
                return match answer {
                    RetainedDirectSend::Queued { message_id } => {
                        Ok(PersonDirectNudgeReply::Delivered { message_id })
                    }
                    RetainedDirectSend::RefusedUnknownTarget { .. } => {
                        refused(Refusal::UnknownSession {})
                    }
                };
            }
        }
        match crate::person_direct_send_boundary::admit_person_direct_send_to_session_held(
            self.execution.statement_host(),
            sender_uses_board,
            &nudge.workspace_id,
            &target,
        )
        .await?
        {
            PersonDirectSendDecision::Admitted => {}
            PersonDirectSendDecision::NotPermitted => return refused(Refusal::NotPermitted {}),
            PersonDirectSendDecision::UnknownSession => {
                return refused(Refusal::UnknownSession {});
            }
            PersonDirectSendDecision::MachineNotAllowed => {
                return refused(Refusal::MachineNotAllowed {});
            }
        }
        let target_central_session_id = match self
            .recipient_standing_held(self.execution.organization(), &target)
            .await?
        {
            Ok(session_id) => session_id,
            Err(
                mail::CentralMailRefusal::UnknownSession { .. }
                | mail::CentralMailRefusal::RecipientSessionEnded { .. },
            ) => return refused(Refusal::UnknownSession {}),
            Err(mail::CentralMailRefusal::RecipientSessionClosed { .. }) => {
                return refused(Refusal::SessionClosed {});
            }
            Err(_) => return refused(Refusal::MachineNotAllowed {}),
        };
        let actor = self.plan_verified_person_actor(person, now).await?;
        if !actor.statements.is_empty() {
            crate::central_statement_values::applied(
                self.execution
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: floor_guards.into_iter().chain(actor.statements).collect(),
                        alarm: central_storage::AlarmUpdate::Unchanged,
                    })
                    .await?,
            )?;
        }
        let result = self
            .direct_messages
            .apply_direct_send(AdmittedDirectSend {
                request: request_key,
                caller: actor.actor,
                send: mail::SendMessageRequest {
                    to: target,
                    body: nudge.body,
                    delivery: mail::MessageDelivery::Auto,
                    reply_to: None,
                },
                target_central_session_id: Some(target_central_session_id),
                sent_at: now,
                accepted_at: now,
                ids: self.execution.shared_ids(),
                confirmation: None,
            })
            .await;
        let answer = match result {
            Ok(DirectSendResult::Committed { message_id, ready }) => {
                (self.mail_delivery_ready)(ready);
                PersonDirectNudgeReply::Delivered { message_id }
            }
            Ok(DirectSendResult::RetainedRefusal { .. }) => PersonDirectNudgeReply::Refused {
                reason: Refusal::UnknownSession {},
            },
            Err(
                fleet_mail::DirectWriteFailure::Conflict
                | fleet_mail::DirectWriteFailure::Read(fleet_mail::DirectReadFailure::Unavailable),
            ) => return Err(StoreFailure::Unavailable),
            Err(fleet_mail::DirectWriteFailure::AnswerLost) => {
                return Err(StoreFailure::AnswerLost);
            }
            Err(error) => return Err(error.into()),
        };
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(&nudge.operation_id) {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(answer)
    }
}
