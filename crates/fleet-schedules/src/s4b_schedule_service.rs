#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Applies schedule commands and their idempotency receipts in one transaction.

use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use std::{future::Future, pin::Pin};
use workspace_ids::SessionRef;
use workspace_model::{operation_content_digest, s4b_schedule_wire as wire};

use crate::s4b_schedule_errors::{failure, finished, not_found, refusal};
use crate::s4b_schedule_repository::{ScheduleRepository, StoredReceipt};
use crate::s4b_schedule_store_rows::{decode_json, json, token};
use crate::s4b_schedule_views::schedule_summary;
use crate::{
    RunTimeoutSeconds, ScheduleActor, ScheduleDefinition, ScheduleEnd, ScheduleEvent,
    ScheduleMachine, ScheduleRecord, ThreadOwnership, admit_schedule, can_mutate_schedule,
};
use wire::{
    ScheduleAnswer, ScheduleCommandReply, ScheduleErrorCode as Code, ScheduleOperation,
    ScheduleResult,
};

pub struct ScheduleService<'tx, T> {
    pub(crate) repository: ScheduleRepository<'tx, T>,
}

pub type ScheduleRecipientAdmission<T> = for<'check> fn(
    &'check mut T,
    &'check SessionRef,
) -> Pin<
    Box<dyn Future<Output = Result<bool, StoreFailure>> + Send + 'check>,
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
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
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
                    if let ScheduleOperation::Create { target, .. } = operation
                        && !admit_recipient(self.repository.tx, target).await?
                    {
                        return Ok(None);
                    }
                    let result = self.write(actor, operation, context).await?;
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
            self.read(actor, operation).await?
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
    ) -> Result<ScheduleResult, StoreFailure> {
        use ScheduleOperation as Op;
        let event = match operation {
            Op::Create {
                operation_id,
                target,
                thread_ownership,
                timing,
                ends_at,
                instruction,
                run_timeout_seconds,
            } => {
                let existing = self.repository.schedules_on_target(target).await?;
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
                let record = match admit_schedule(definition, &existing, context) {
                    Ok(record) => record,
                    Err(error) => return refusal(operation, error),
                };
                let schedule = Box::new(schedule_summary(&record)?);
                self.repository.save_schedule(None, &record).await?;
                return Ok(ScheduleResult::Answered(ScheduleAnswer::Created {
                    operation_id: operation_id.clone(),
                    schedule,
                }));
            }
            Op::UpdateInstruction { instruction, .. } => ScheduleEvent::UpdateInstruction {
                by: actor.clone(),
                instruction: instruction.clone(),
            },
            Op::UpdateTimeout {
                run_timeout_seconds,
                ..
            } => ScheduleEvent::UpdateTimeout {
                by: actor.clone(),
                timeout: checked_timeout(*run_timeout_seconds)?,
            },
            Op::Disable { .. } => ScheduleEvent::Disable { by: actor.clone() },
            Op::Enable { .. } => ScheduleEvent::Enable { by: actor.clone() },
            Op::List { .. } | Op::Show { .. } | Op::RunsList { .. } | Op::RunShow { .. } => {
                return Err(corrupt("schedule write"));
            }
        };
        let id = operation
            .schedule_id()
            .ok_or_else(|| corrupt("schedule_id"))?;
        let operation_id = operation
            .operation_id()
            .ok_or_else(|| corrupt("operation_id"))?
            .clone();
        let Some(record) = self.repository.schedule(id).await? else {
            return not_found(operation, Code::ScheduleNotFound);
        };
        if let Err(error) = can_mutate_schedule(actor, &record) {
            return refusal(operation, error);
        }
        let (next, _) = match ScheduleMachine::transition(&record, event, context) {
            Ok(transition) => transition,
            Err(TransitionError::Domain(error)) => return refusal(operation, error),
            Err(TransitionError::NotAllowed { .. }) => return finished(operation),
            Err(TransitionError::Stale) => return Err(StoreFailure::Unavailable),
        };
        let schedule = Box::new(schedule_summary(&next)?);
        if next != record {
            self.repository.save_schedule(Some(&record), &next).await?;
        }
        let answer = match operation {
            Op::UpdateInstruction { .. } => ScheduleAnswer::InstructionUpdated {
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
            Op::Create { .. }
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
        reason: crate::StartFailureReason,
        context: &mut Context<'_>,
    ) -> Result<(), StoreFailure> {
        crate::s4b_schedule_execution::record_start_dispatch_failed(
            &mut self.repository,
            id,
            attempt,
            reason,
            context,
        )
        .await
    }

    pub async fn report_run_outcome(
        &mut self,
        machine: &workspace_ids::MachineId,
        run_id: &crate::ScheduleRunId,
        attempt: crate::StartAttempt,
        outcome: crate::s4b_run_reports::RunOutcome,
        context: &mut Context<'_>,
    ) -> Result<crate::s4b_run_reports::RunReportResult, StoreFailure> {
        crate::s4b_run_reports::report_run_outcome(
            &mut self.repository,
            machine,
            run_id,
            attempt,
            outcome,
            context,
        )
        .await
    }
}

pub(crate) fn visible(actor: &ScheduleActor, record: &ScheduleRecord) -> bool {
    can_mutate_schedule(actor, record).is_ok()
}

fn checked_timeout(timeout: wire::RunTimeoutSeconds) -> Result<RunTimeoutSeconds, StoreFailure> {
    RunTimeoutSeconds::try_from(timeout.seconds()).map_err(|_| corrupt("run_timeout_seconds"))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "s4b_schedule_service_test.rs"]
mod tests;
