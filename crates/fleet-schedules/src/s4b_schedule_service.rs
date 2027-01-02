#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies schedule commands and their idempotency receipts in one transaction.

use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use std::{future::Future, pin::Pin};
use workspace_ids::{CentralSessionId, SessionRef};
use workspace_model::{operation_content_digest, s4b_schedule_wire as wire};

use crate::s4b_schedule_errors::{failure, finished, not_found, refusal};
use crate::s4b_schedule_repository::{ScheduleRepository, StoredReceipt};
use crate::s4b_schedule_store_rows::{StoredScheduleEntry, decode_json, json, token};
use crate::s4b_schedule_views::schedule_summary;
use crate::{
    RunTimeoutSeconds, ScheduleActor, ScheduleDefinition, ScheduleEnd, ScheduleEvent,
    ScheduleMachine, ThreadOwnership, admit_schedule, can_mutate_schedule,
};
use wire::{
    ScheduleAnswer, ScheduleCommandReply, ScheduleErrorCode as Code, ScheduleOperation,
    ScheduleResult,
};

pub struct ScheduleService<'tx, T> {
    pub(crate) repository: ScheduleRepository<'tx, T>,
}

/// Result of checking a schedule target session on creation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AdmittedScheduleRecipient {
    Closed,
    Refused,
    Admitted {
        central_session_id: Option<CentralSessionId>,
    },
}

pub type ScheduleRecipientAdmission<T> = for<'check> fn(
    &'check mut T,
    &'check SessionRef,
) -> Pin<
    Box<dyn Future<Output = Result<AdmittedScheduleRecipient, StoreFailure>> + Send + 'check>,
>;

impl<'tx, T> ScheduleService<'tx, T> {
    pub fn new(transaction: &'tx mut T) -> Self {
        Self {
            repository: ScheduleRepository { tx: transaction },
        }
    }
}

impl From<&wire::ScheduleCaller> for ScheduleActor {
    fn from(caller: &wire::ScheduleCaller) -> Self {
        match caller {
            wire::ScheduleCaller::Session { session } => Self::Session {
                session: session.clone(),
            },
            wire::ScheduleCaller::Person { person_id } => Self::Person {
                person_id: person_id.clone(),
            },
            wire::ScheduleCaller::Owner { person_id } => Self::Owner {
                person_id: person_id.clone(),
            },
        }
    }
}

impl<T: CentralTransaction> ScheduleService<'_, T>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    /// Returns no reply when a fresh create fails recipient admission. No receipt is stored.
    pub async fn execute(
        &mut self,
        actor: &ScheduleActor,
        operation: &ScheduleOperation,
        context: &mut Context<'_>,
        admit_recipient: ScheduleRecipientAdmission<T>,
    ) -> Result<Option<ScheduleCommandReply>, StoreFailure> {
        let subject = operation.subject();
        let result = if let Some(id) = operation.operation_id() {
            let caller_scope = json(actor, "caller_scope")?;
            let operation_kind = format!(
                "s4b_schedule_{}",
                token(&operation.kind(), "operation_kind")?
            );
            let request_fingerprint =
                operation_content_digest(operation).map_err(|_| corrupt("request_fingerprint"))?;
            match self.repository.receipt(id.as_str()).await? {
                Some(stored)
                    if stored.caller_scope == caller_scope
                        && stored.operation_kind == operation_kind
                        && stored.request_fingerprint == request_fingerprint =>
                {
                    decode_json(&stored.reply_json, "reply_json")?
                }
                Some(_) => failure(
                    operation,
                    Code::OperationIdReused,
                    wire::ScheduleErrorStage::Admission,
                    wire::ScheduleErrorClass::OperationConflict {},
                    wire::ScheduleNextAction::RefreshThenDecide,
                )?,
                None => {
                    let target_central_session_id =
                        if let ScheduleOperation::Create { target, .. }
                        | ScheduleOperation::Import { target, .. } = operation
                        {
                            match admit_recipient(self.repository.tx, target).await? {
                                AdmittedScheduleRecipient::Closed => {
                                    let result = failure(
                                        operation,
                                        Code::RecipientSessionClosed,
                                        wire::ScheduleErrorStage::Admission,
                                        wire::ScheduleErrorClass::InvalidRequest {
                                            field: wire::ScheduleFieldName::Target,
                                        },
                                        wire::ScheduleNextAction::FixRequest,
                                    )?;
                                    return Ok(Some(ScheduleCommandReply { subject, result }));
                                }
                                AdmittedScheduleRecipient::Refused => return Ok(None),
                                AdmittedScheduleRecipient::Admitted { central_session_id } => {
                                    central_session_id
                                }
                            }
                        } else {
                            None
                        };
                    let result = self
                        .write(
                            actor,
                            operation,
                            context,
                            target_central_session_id.as_ref(),
                        )
                        .await?;
                    self.repository
                        .save_receipt(
                            id.as_str(),
                            StoredReceipt {
                                caller_scope,
                                operation_kind,
                                request_fingerprint,
                                reply_json: json(&result, "reply_json")?,
                            },
                            context.now,
                        )
                        .await?;
                    result
                }
            }
        } else {
            self.read(context.now, actor, operation).await?
        };
        let fits = match &result {
            ScheduleResult::Answered(answer) => answer.answers(&subject),
            ScheduleResult::Failed(error) => error.concerns(&subject),
        };
        if !fits {
            return Err(corrupt("schedule reply"));
        }
        Ok(Some(ScheduleCommandReply { subject, result }))
    }

    async fn write(
        &mut self,
        actor: &ScheduleActor,
        operation: &ScheduleOperation,
        context: &mut Context<'_>,
        target_central_session_id: Option<&CentralSessionId>,
    ) -> Result<ScheduleResult, StoreFailure> {
        use ScheduleOperation as Op;
        if matches!(
            operation,
            Op::CreateInstruction { .. } | Op::UpdateInstructionTemplate { .. }
        ) {
            return self.revise_template(actor, operation, context).await;
        }
        if let Op::Import { .. } = operation {
            return self
                .import_schedules(actor, operation, context, target_central_session_id)
                .await;
        }
        if let Op::Create {
            operation_id,
            target,
            thread_ownership,
            catch_up_on_reconnect,
            run_session_mode,
            fresh_launch,
            instruction_template_id,
            instruction_revision,
            timing,
            ends_at,
            instruction,
            run_timeout_seconds,
        } = operation
        {
            let existing = self
                .repository
                .schedules_on_target(target, target_central_session_id)
                .await?;
            let definition = ScheduleDefinition {
                caller: actor.clone(),
                target: target.clone(),
                ownership: match thread_ownership {
                    wire::ThreadOwnership::OwnThread => ThreadOwnership::OwnThread,
                    wire::ThreadOwnership::ExistingSession => ThreadOwnership::ExistingSession,
                },
                timing: timing.clone(),
                instruction: instruction.clone(),
                run_timeout: checked_timeout(*run_timeout_seconds)?,
                ends_at: match *ends_at {
                    wire::ScheduleEnd::None {} => ScheduleEnd::None {},
                    wire::ScheduleEnd::At { at } => ScheduleEnd::At { at },
                },
            };
            let mut record = match admit_schedule(definition, &existing, context) {
                Ok(record) => record,
                Err(error) => return refusal(operation, error),
            };
            record.catch_up_on_reconnect = *catch_up_on_reconnect;
            record.run_session_mode = run_session_mode.unwrap_or(record.run_session_mode);
            record.fresh_launch = fresh_launch.as_deref().cloned();
            record.instruction_template_id = instruction_template_id.clone();
            record.instruction_revision = *instruction_revision;
            if let Err(error) = record.check() {
                return refusal(operation, error);
            }
            if record.fresh_launch.is_some()
                && !self
                    .may_launch_child(actor, target, target_central_session_id)
                    .await?
            {
                return refusal(operation, crate::ScheduleRefusal::NotAuthorized {});
            }
            if let Some(error) = self.bind_instruction(&mut record, actor, operation).await? {
                return Ok(error);
            }
            let schedule = Box::new(schedule_summary(&record)?);
            self.repository
                .save_schedule(None, &record, target_central_session_id)
                .await?;
            return Ok(ScheduleResult::Answered(ScheduleAnswer::Created {
                operation_id: operation_id.clone(),
                schedule,
            }));
        }
        let id = operation
            .schedule_id()
            .ok_or_else(|| corrupt("schedule_id"))?;
        let operation_id = operation
            .operation_id()
            .ok_or_else(|| corrupt("operation_id"))?
            .clone();
        let Some(entry) = self.repository.schedule_entry(id).await? else {
            return not_found(operation, Code::ScheduleNotFound);
        };
        let caller_central = match actor {
            ScheduleActor::Session { session } => self.repository.live_session(session).await?,
            ScheduleActor::Person { .. } | ScheduleActor::Owner { .. } => None,
        };
        let effective_actor = if can_mutate_schedule(actor, &entry.record).is_ok() {
            actor.clone()
        } else if matches!(actor, ScheduleActor::Session { .. })
            && caller_central.is_some()
            && caller_central == entry.target_central_session_id
        {
            ScheduleActor::Session {
                session: entry.record.target.clone(),
            }
        } else if let Err(error) = can_mutate_schedule(actor, &entry.record) {
            return refusal(operation, error);
        } else {
            actor.clone()
        };
        let event = match operation {
            Op::UpdateInstruction { instruction, .. } => ScheduleEvent::UpdateInstruction {
                by: effective_actor,
                instruction: instruction.clone(),
            },
            Op::UpdateTiming {
                timing, ends_at, ..
            } => ScheduleEvent::UpdateTiming {
                by: effective_actor,
                timing: timing.clone(),
                ends_at: match *ends_at {
                    wire::ScheduleEnd::None {} => ScheduleEnd::None {},
                    wire::ScheduleEnd::At { at } => ScheduleEnd::At { at },
                },
            },
            Op::UpdateTimeout {
                run_timeout_seconds,
                ..
            } => ScheduleEvent::UpdateTimeout {
                by: effective_actor,
                timeout: checked_timeout(*run_timeout_seconds)?,
            },
            Op::Disable { .. } => ScheduleEvent::Disable {
                by: effective_actor,
            },
            Op::Enable { .. } => ScheduleEvent::Enable {
                by: effective_actor,
            },
            Op::CreateInstruction { .. }
            | Op::UpdateInstructionTemplate { .. }
            | Op::ShowInstruction { .. }
            | Op::ListInstructions { .. }
            | Op::ListInstructionRevisions { .. }
            | Op::Export { .. }
            | Op::Import { .. }
            | Op::Create { .. }
            | Op::List { .. }
            | Op::Show { .. }
            | Op::RunsList { .. }
            | Op::RunShow { .. } => {
                return Err(corrupt("schedule write"));
            }
        };
        let record = entry.record;
        let (mut next, _) = match ScheduleMachine::transition(&record, event, context) {
            Ok(transition) => transition,
            Err(TransitionError::Domain(error)) => return refusal(operation, error),
            Err(TransitionError::NotAllowed { .. }) => return finished(operation),
            Err(TransitionError::Stale) => return Err(StoreFailure::Unavailable),
        };
        if let Op::UpdateInstruction {
            instruction_template_id,
            instruction_revision,
            ..
        } = operation
        {
            next.instruction_template_id = instruction_template_id.clone();
            next.instruction_revision = *instruction_revision;
            if let Some(error) = self.bind_instruction(&mut next, actor, operation).await? {
                return Ok(error);
            }
            next.updated_at = next.updated_at.max(context.now);
        }
        let schedule = Box::new(schedule_summary(&next)?);
        if next != record {
            self.repository
                .save_schedule(
                    Some(&record),
                    &next,
                    entry.target_central_session_id.as_ref(),
                )
                .await?;
        }
        let answer = match operation {
            Op::UpdateInstruction { .. } => ScheduleAnswer::InstructionUpdated {
                operation_id,
                schedule,
            },
            Op::UpdateTiming { .. } => ScheduleAnswer::TimingUpdated {
                operation_id,
                schedule,
            },
            Op::UpdateTimeout { .. } => ScheduleAnswer::TimeoutUpdated {
                operation_id,
                schedule,
            },
            Op::Disable { .. } => ScheduleAnswer::Disabled {
                operation_id,
                schedule,
            },
            Op::Enable { .. } => ScheduleAnswer::Enabled {
                operation_id,
                schedule,
            },
            Op::CreateInstruction { .. }
            | Op::UpdateInstructionTemplate { .. }
            | Op::ShowInstruction { .. }
            | Op::ListInstructions { .. }
            | Op::ListInstructionRevisions { .. }
            | Op::Export { .. }
            | Op::Import { .. }
            | Op::Create { .. }
            | Op::Show { .. }
            | Op::List { .. }
            | Op::RunShow { .. }
            | Op::RunsList { .. } => {
                return Err(corrupt("schedule write answer"));
            }
        };
        Ok(ScheduleResult::Answered(answer))
    }

    pub async fn fire_schedule(
        &mut self,
        id: &workspace_ids::AutomationId,
        occurrence: central_engine_model::EngineTime,
        connected: &(dyn Fn(&workspace_ids::MachineId) -> bool + Sync),
        context: &mut Context<'_>,
    ) -> Result<crate::s4b_schedule_execution::ScheduleDueResult, StoreFailure> {
        crate::s4b_schedule_execution::fire_schedule(
            &mut self.repository,
            id,
            occurrence,
            connected,
            context,
        )
        .await
    }

    pub async fn progress_run(
        &mut self,
        id: &crate::ScheduleRunId,
        occurrence: central_engine_model::EngineTime,
        connected: &(dyn Fn(&workspace_ids::MachineId) -> bool + Sync),
        context: &mut Context<'_>,
    ) -> Result<crate::s4b_schedule_execution::ScheduleDueResult, StoreFailure> {
        crate::s4b_schedule_execution::progress_run(
            &mut self.repository,
            id,
            occurrence,
            connected,
            context,
        )
        .await
    }

    pub async fn record_start_dispatch_failed(
        &mut self,
        id: &crate::ScheduleRunId,
        attempt: crate::StartAttempt,
        failure: crate::StartDispatchFailure,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        crate::s4b_schedule_execution::record_start_dispatch_failed(
            &mut self.repository,
            id,
            attempt,
            failure,
            context,
        )
        .await
    }

    pub async fn schedule_start_is_owed(
        &mut self,
        id: &crate::ScheduleRunId,
        attempt: crate::StartAttempt,
        machine: &workspace_ids::MachineId,
        enrollment: &str,
        session_id: &workspace_ids::SessionId,
    ) -> Result<bool, StoreFailure> {
        crate::s4b_schedule_execution::schedule_start_is_owed(
            &mut self.repository,
            id,
            attempt,
            machine,
            enrollment,
            session_id,
        )
        .await
    }

    pub async fn report_run_outcome(
        &mut self,
        machine: &workspace_ids::MachineId,
        enrollment: Option<&str>,
        run_id: &crate::ScheduleRunId,
        attempt: crate::StartAttempt,
        outcome: crate::s4b_run_reports::RunOutcome,
        context: &mut Context<'_>,
    ) -> Result<crate::s4b_run_reports::RunReportResult, StoreFailure> {
        crate::s4b_run_reports::report_run_outcome(
            &mut self.repository,
            machine,
            enrollment,
            run_id,
            attempt,
            outcome,
            context,
        )
        .await
    }
}

pub(crate) fn visible_entry(
    actor: &ScheduleActor,
    caller_central: Option<&CentralSessionId>,
    entry: &StoredScheduleEntry,
) -> bool {
    can_mutate_schedule(actor, &entry.record).is_ok()
        || (matches!(actor, ScheduleActor::Session { .. })
            && caller_central.is_some()
            && caller_central == entry.target_central_session_id.as_ref())
}

fn checked_timeout(timeout: wire::RunTimeoutSeconds) -> Result<RunTimeoutSeconds, StoreFailure> {
    RunTimeoutSeconds::try_from(timeout.seconds()).map_err(|_| corrupt("run_timeout_seconds"))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "s4b_schedule_service_test.rs"]
mod tests;
