//! Central-only admitted request ledger; cached answers precede mutable decisions.
use crate::{ApplyingRequestFailure, WorkspaceCaller, applying_request_failure::applying_refusal};
use crate::{WorkspaceRuntime, central_statement_values, engine::query_registry::alarm_update};
use central_link_protocol::ReplyPayload;
use central_storage::{BatchOutcome, StatementBatch, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_runtime_ports::{
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use workspace_model as m;
use workspace_model::central_mail as mail;
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    #[cfg(feature = "test-support")]
    pub async fn request_central(
        &self,
        caller: &WorkspaceCaller,
        request: mail::CentralMailRequest,
    ) -> Result<mail::CentralMailResult, StoreFailure> {
        // Direct fixture calls consume the answer at this boundary. Production
        // transports carry the token separately through their actual writer.
        let reply = self.request_central_answer(caller, request).await;
        if let Some(after) = reply.after_reply {
            self.reply_accepted(after).await;
        }
        reply.answer
    }

    pub async fn request_central_answer(
        &self,
        caller: &WorkspaceCaller,
        request: mail::CentralMailRequest,
    ) -> fleet_engine::Answer<Result<mail::CentralMailResult, StoreFailure>> {
        let result = self.request_central_with_authority(caller, request).await;
        result.map(|answer| match answer {
            Ok(reply) => Ok(reply),
            Err(ApplyingRequestFailure::Authority(cause)) => {
                Ok(ReplyPayload::mail_authority_refused(cause))
            }
            Err(ApplyingRequestFailure::Store(error)) => Err(error),
        })
    }

    pub async fn request_central_with_authority(
        &self,
        caller: &WorkspaceCaller,
        request: mail::CentralMailRequest,
    ) -> fleet_engine::Answer<Result<mail::CentralMailResult, ApplyingRequestFailure>> {
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeCentralMailApplying)
            .await;
        // The request path answers as on main; the due batch that follows checks
        // the organization stamp once for this event before any unit (P3).
        let turns = fleet_runtime::ReplyTurns::default();
        let result = self.execute_central(caller, request, &turns).await;
        // Due work and publication cannot replace this event's durable answer.
        let after_reply = self
            .prepare_after_reply()
            .await
            .map(|work| work.with_turns(turns));
        let answer = match result {
            Err(ApplyingRequestFailure::Store(
                StoreFailure::Unavailable | StoreFailure::AnswerLost,
            )) => Ok(mail::CentralMailResult::CentralUnavailable),
            result => result,
        };
        fleet_engine::Answer {
            answer,
            after_reply,
        }
    }
    async fn execute_central(
        &self,
        caller: &WorkspaceCaller,
        request: mail::CentralMailRequest,
        turns: &fleet_runtime::ReplyTurns,
    ) -> Result<mail::CentralMailResult, ApplyingRequestFailure> {
        use mail::{CentralMailRefusal as Refusal, CentralMailResult as Result};
        let _turn = self.execution.take_central_turn().await.before_reply(turns);
        let checked = match self.authenticate_request_session(caller).await? {
            Ok(actor) => actor,
            Err(reason) => return Ok(Result::Refused(Refusal::Workspace(reason))),
        };
        if let Err(reason) = self
            .access()
            .admit_workspace(
                self,
                caller.caller(),
                caller.connection().attachment_ref(),
                None,
            )
            .await?
        {
            return applying_refusal(reason, |reason| Result::Refused(Refusal::Workspace(reason)));
        }
        let identity = match caller.caller() {
            m::Caller::Session(session) => m::Identity::AgentSession {
                session: session.clone(),
            },
            m::Caller::Person { person_id, .. } => m::Identity::Person {
                person_id: person_id.clone(),
            },
        };
        let digest = fleet_runtime::workspace_request_log::digest(&request.operation)?;
        let now = self.execution.now()?;
        let cutoff = (now - chrono::Duration::hours(24)).to_rfc3339();
        if matches!(
            &request.operation,
            mail::CentralMailOperation::SendMessage { .. }
        ) {
            return Ok(self
                .execute_direct_send(
                    caller.organization_id(),
                    identity,
                    checked,
                    request,
                    now,
                    digest,
                )
                .await?);
        }
        let (authenticated_actor, confirmation) = match checked {
            Some(session) => (Some(session.actor), session.confirmation),
            None => (None, None),
        };
        let rows = self
            .execution
            .statement_host()
            .read(fleet_request_log::lookup_organization_request(
                &request.request_id,
                &cutoff,
            ))
            .await?;
        if let Some(row) = rows.rows.first() {
            let actor = match authenticated_actor {
                Some(actor) => actor,
                None => self.access().resolve_identity(&identity).await?,
            };
            if string(&rows, row, "caller")? != actor.as_str()
                || string(&rows, row, "content_digest")? != digest
            {
                return Ok(Result::Refused(Refusal::Workspace(
                    m::RefusalReason::RequestIdReused,
                )));
            }
            let answer: Result = json(string(&rows, row, "answer")?, "runtime_request_log.answer")?;
            if matches!(
                answer,
                Result::Conflict | Result::OutcomeUnknown | Result::CentralUnavailable
            ) {
                return Err(corrupt("runtime_request_log.answer").into());
            }
            // A committed request may have lost its alarm publication before its reply.
            let repair = async {
                central_statement_values::applied(
                    self.execution
                        .statement_host()
                        .run_batch(StatementBatch {
                            statements: confirmation.into_iter().collect(),
                            alarm: alarm_update(),
                        })
                        .await?,
                )
            }
            .await;
            match repair {
                Ok(()) => {}
                Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                    return Ok(Result::OutcomeUnknown);
                }
                Err(
                    error
                    @ (StoreFailure::Corrupt { .. } | StoreFailure::AlarmUnpublishable { .. }),
                ) => return Err(error.into()),
            }
            return Ok(answer);
        }
        let fresh_wake =
            match crate::central_mail_time::decode_fresh_request(&request.operation, now) {
                Ok(command) => command,
                Err(reason) => return Ok(Result::Refused(reason)),
            };
        let new_timer_target = match &request.operation {
            mail::CentralMailOperation::SetWake { target, .. }
            | mail::CentralMailOperation::SetAutomation { target, .. } => Some(target),
            _ => None,
        };
        if let Some(target) = new_timer_target
            && let Some(reason) = self
                .recipient_refusal_held(caller.organization_id(), target)
                .await?
        {
            return Ok(Result::Refused(reason));
        }
        let actor = match authenticated_actor {
            Some(actor) => actor,
            None => self.access().resolve_identity(&identity).await?,
        };
        let decision = if let Some(command) = fresh_wake {
            self.plan_fresh_wake(command)?
        } else if let mail::CentralMailOperation::SetNoticeCadence { cadence } = &request.operation
        {
            if !matches!(caller.caller(), m::Caller::Session(_)) {
                Err(Refusal::NotSession)
            } else {
                let statements = fleet_notices::plan_notice_cadence_held(
                    self.execution.statement_host(),
                    &actor,
                    *cadence,
                    now,
                )
                .await?;
                Ok((
                    statements,
                    mail::CentralMailAnswer::NoticeCadenceSet { cadence: *cadence },
                ))
            }
        } else {
            self.plan_timer_request(&request.operation, now).await?
        };
        let (mut statements, answer) = match decision {
            Ok((mut statements, answer)) => {
                statements.extend(confirmation);
                (statements, Result::Done(answer))
            }
            Err(reason) => (
                fleet_engine::DueWritePlan::default(),
                Result::Refused(reason),
            ),
        };

        statements.extend(fleet_request_log::retain_organization_request(
            &request.request_id,
            &actor,
            &digest,
            &answer,
            &now.to_rfc3339(),
            &cutoff,
        )?);
        #[cfg(feature = "test-support")]
        if matches!(
            &answer,
            Result::Done(mail::CentralMailAnswer::WakeSet { .. })
        ) {
            self.execution
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeWakeRequestCommit)
                .await;
        }
        match self
            .execution
            .statement_host()
            .run_batch(statements.into_batch())
            .await
        {
            Ok(BatchOutcome::Applied { .. }) => {}
            // A rejected statement keeps main's store-outage answer on this path.
            Ok(BatchOutcome::StatementRejected { .. }) => return Ok(Result::CentralUnavailable),
            Ok(_) => return Ok(Result::Conflict),
            Err(StoreFailure::AnswerLost) => return Ok(Result::OutcomeUnknown),
            Err(StoreFailure::Unavailable) => return Ok(Result::CentralUnavailable),
            Err(error) => return Err(error.into()),
        }
        drop(_turn);
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(&request.request_id) {
            return Ok(Result::OutcomeUnknown);
        }
        Ok(answer)
    }
}
