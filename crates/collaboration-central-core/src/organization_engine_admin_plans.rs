//! P8's four admin operations on the existing organization-admin owner: the
//! reads answer from storage; retry and discard retain their answer under the
//! operation ID, so a replay returns it as CreateWorkspace's does.
use crate::{
    AdminRefusal, WorkspaceRuntime,
    engine_admin_types::{
        EngineAdminResult, EngineAttemptAction, EngineAttemptCommand, EngineKindHealth,
        EngineRetiredItem, FreshEngineOperation,
    },
    workspace_runtime::engine_admin_dispatch::KIND_REGISTRY,
};
use central_storage::{AlarmUpdate, BatchOutcome, GuardedStatement, StatementBatch, StoreFailure};
use fleet_engine::{AttemptRefusal, DiscardOutcome, FleetEngine};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_runtime_ports::{
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use workspace_model::{ActorIdentityId, Timestamp};

/// What the admin batch carries for one engine operation.
pub(crate) struct EngineAdminPlan {
    pub result: EngineAdminResult,
    statements: Vec<GuardedStatement>,
    alarm: AlarmUpdate,
    /// Discard already committed its batch through `handle`.
    committed: bool,
}
impl EngineAdminPlan {
    fn read(result: EngineAdminResult) -> Self {
        Self {
            result,
            statements: vec![],
            alarm: AlarmUpdate::Unchanged,
            committed: false,
        }
    }
}

enum OperationReceipt {
    Replay(EngineAdminPlan),
    Fresh(FreshEngineOperation),
}

fn refusal(refusal: AttemptRefusal) -> EngineAdminResult {
    EngineAdminResult::Refused {
        reason: match refusal {
            AttemptRefusal::NotFound => AdminRefusal::NotFound,
            AttemptRefusal::NotRetired => AdminRefusal::NotRetired,
            AttemptRefusal::DiscardUnsupported => AdminRefusal::DiscardUnsupported,
            AttemptRefusal::DiscardSuperseded => AdminRefusal::Stale,
            AttemptRefusal::SubjectUnreadable => AdminRefusal::SubjectUnreadable,
        },
    }
}

fn retained_engine_result(encoded: &str) -> Result<EngineAdminResult, StoreFailure> {
    let answer: EngineAdminResult =
        serde_json::from_value(json(encoded, "runtime_request_log.answer")?)
            .map_err(|_| corrupt("runtime_request_log.answer"))?;
    match answer {
        EngineAdminResult::EngineRetried {}
        | EngineAdminResult::EngineDiscarded {}
        | EngineAdminResult::Refused {
            reason:
                AdminRefusal::NotFound
                | AdminRefusal::NotRetired
                | AdminRefusal::DiscardUnsupported
                | AdminRefusal::Stale
                | AdminRefusal::SubjectUnreadable
                | AdminRefusal::Conflict,
        } => Ok(answer),
        EngineAdminResult::Refused { .. }
        | EngineAdminResult::EngineHealth { .. }
        | EngineAdminResult::EngineRetired { .. } => Err(corrupt("runtime_request_log.answer")),
    }
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(crate) async fn engine_health_result(&self) -> Result<EngineAdminPlan, StoreFailure> {
        let deliveries = self
            .execution
            .statement_host()
            .read(central_storage::Statement {
                sql: include_str!("retention/retired_wake_presence.sql"),
                args: vec![],
            })
            .await?;
        let has_retired_wake_deliveries = match deliveries.rows.as_slice() {
            [row] => match row.as_slice() {
                [central_storage::SqlValue::Integer(value)] if matches!(value.get(), 0 | 1) => {
                    value.get() == 1
                }
                _ => return Err(corrupt("automation_wake_deliveries.state")),
            },
            _ => return Err(corrupt("automation_wake_deliveries.state")),
        };
        let health = FleetEngine::new(self)
            .read_engine_attempt_health(&KIND_REGISTRY)
            .await?;
        Ok(EngineAdminPlan::read(EngineAdminResult::EngineHealth {
            kinds: health
                .health_by_machine_kind
                .into_iter()
                .map(|kind| EngineKindHealth {
                    kind: kind.machine_kind,
                    failing: kind.failing_attempt_count,
                    retired: kind.retired_attempt_count,
                    oldest_first_failed_at: kind.oldest_first_failed_at,
                    last_failure: kind.latest_failure_class,
                })
                .collect(),
            alarm: health.published_alarm_at,
            alarm_missing: health.alarm_missing,
            has_retired_wake_deliveries,
        }))
    }

    pub(crate) async fn engine_retired_result(
        &self,
        after: Option<uuid::Uuid>,
        limit: u16,
    ) -> Result<EngineAdminPlan, StoreFailure> {
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let (items, next) = FleetEngine::new(self)
            .read_retired_attempt_page(&KIND_REGISTRY, &mut skipped, after, limit)
            .await?;
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::RetiredAttempts,
                    skipped,
                });
        }
        Ok(EngineAdminPlan::read(EngineAdminResult::EngineRetired {
            items: items
                .into_iter()
                .map(|item| EngineRetiredItem {
                    attempt_id: item.attempt_id,
                    kind: item.machine_kind,
                    subject_key: item.subject_key,
                    failure_class: item.failure_class,
                    count: item.failure_count,
                    retired_at: item.retired_at,
                    last_failure: item.last_failure_detail,
                })
                .collect(),
            next,
        }))
    }

    async fn engine_operation_receipt(
        &self,
        command: &EngineAttemptCommand,
        now: Timestamp,
    ) -> Result<OperationReceipt, StoreFailure> {
        if &command.organization_id != self.execution.organization() {
            return Err(StoreFailure::Unavailable);
        }
        let operation = command.operation_id.clone();
        let actor = self
            .plan_verified_person_actor(&command.person_id, now)
            .await?;
        let cutoff = (now - chrono::Duration::hours(24)).to_rfc3339();
        let logged = self
            .execution
            .statement_host()
            .read(fleet_request_log::lookup_organization_request(
                &operation, &cutoff,
            ))
            .await?;
        if logged.rows.len() > 1 {
            return Err(corrupt("runtime_request_log.request_id"));
        }
        let Some(row) = logged.rows.first() else {
            return Ok(OperationReceipt::Fresh(FreshEngineOperation {
                operation,
                actor: actor.actor,
                statements: actor.statements,
                cutoff,
            }));
        };
        let stored_actor: ActorIdentityId = string(&logged, row, "caller")?
            .parse()
            .map_err(|_| corrupt("runtime_request_log.caller"))?;
        if stored_actor != actor.actor
            || string(&logged, row, "content_digest")? != command.intent_digest
        {
            return Ok(OperationReceipt::Replay(EngineAdminPlan::read(
                EngineAdminResult::Refused {
                    reason: AdminRefusal::Conflict,
                },
            )));
        }
        let encoded = string(&logged, row, "answer")?;
        Ok(OperationReceipt::Replay(EngineAdminPlan::read(
            retained_engine_result(encoded)?,
        )))
    }

    #[cfg(feature = "test-support")]
    pub(crate) async fn apply_engine_attempt(
        &self,
        command: &EngineAttemptCommand,
        action: EngineAttemptAction,
    ) -> Result<EngineAdminResult, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        let now = self.execution.now()?;
        self.apply_engine_attempt_in_turn(command, action, Vec::new(), None, now)
            .await
    }

    /// The caller owns the organization turn, including the floor check and receipt lookup.
    pub(crate) async fn apply_engine_attempt_in_turn(
        &self,
        command: &EngineAttemptCommand,
        action: EngineAttemptAction,
        mut admission: Vec<GuardedStatement>,
        require_fresh_second_factor: Option<&central_person_link::PersonSocketAttachment>,
        now: Timestamp,
    ) -> Result<EngineAdminResult, StoreFailure> {
        let fresh = match self.engine_operation_receipt(command, now).await? {
            OperationReceipt::Replay(plan) => return Ok(plan.result),
            OperationReceipt::Fresh(fresh) => fresh,
        };
        // A step-up challenge must leave the operation id available for a fresh attempt.
        if require_fresh_second_factor
            .is_some_and(|person| !person.has_fresh_second_factor(now.timestamp_millis()))
        {
            return Ok(EngineAdminResult::Refused {
                reason: AdminRefusal::SecondFactorRequired,
            });
        }
        let (planned, guard_failed) = match action {
            EngineAttemptAction::Retry => {
                let planned = self.prepare_engine_retry(command, fresh, now).await?;
                // A concurrent retry deleted the record first.
                (planned, AdminRefusal::NotFound)
            }
            EngineAttemptAction::Discard => {
                let planned = self
                    .prepare_engine_discard(command, fresh, &mut admission, now)
                    .await?;
                if planned.committed {
                    return Ok(planned.result);
                }
                (planned, AdminRefusal::Conflict)
            }
        };
        admission.extend(planned.statements);
        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements: admission,
                alarm: planned.alarm,
            })
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(planned.result),
            BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
            BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. } => {
                Ok(EngineAdminResult::Refused {
                    reason: guard_failed,
                })
            }
        }
    }

    /// Retry: the guarded delete and its retained answer ride in the admin batch,
    /// which re-arms the alarm so an idle object wakes for the subject.
    async fn prepare_engine_retry(
        &self,
        command: &EngineAttemptCommand,
        fresh: FreshEngineOperation,
        now: Timestamp,
    ) -> Result<EngineAdminPlan, StoreFailure> {
        let FreshEngineOperation {
            operation,
            actor,
            statements,
            cutoff,
        } = fresh;
        let mut statements = fleet_engine::DueWritePlan::from(statements);
        let result = match FleetEngine::new(self)
            .plan_retired_attempt_retry(&KIND_REGISTRY, command.attempt_id, now)
            .await?
        {
            Ok(retry) => {
                statements.append(retry);
                statements.require_recompute();
                EngineAdminResult::EngineRetried {}
            }
            Err(reason) => refusal(reason),
        };
        statements.extend(fleet_request_log::retain_organization_request(
            &operation,
            &actor,
            &command.intent_digest,
            &result,
            &now.to_rfc3339(),
            &cutoff,
        )?);
        let batch = statements.into_batch();
        Ok(EngineAdminPlan {
            alarm: batch.alarm,
            result,
            statements: batch.statements,
            committed: false,
        })
    }

    /// Discard: the admission writes, the retained answer and the guarded delete
    /// commit with the subject's Discard transition; a refusal falls back to the
    /// ordinary admin batch with the refusal retained.
    async fn prepare_engine_discard(
        &self,
        command: &EngineAttemptCommand,
        fresh: FreshEngineOperation,
        admission: &mut Vec<GuardedStatement>,
        now: Timestamp,
    ) -> Result<EngineAdminPlan, StoreFailure> {
        let FreshEngineOperation {
            operation,
            actor,
            mut statements,
            cutoff,
        } = fresh;
        let retain = |result: &EngineAdminResult| {
            fleet_request_log::retain_organization_request(
                &operation,
                &actor,
                &command.intent_digest,
                result,
                &now.to_rfc3339(),
                &cutoff,
            )
        };
        let mut committed = admission.clone();
        committed.extend(statements.clone());
        committed.extend(retain(&EngineAdminResult::EngineDiscarded {})?);
        match FleetEngine::new(self)
            .discard_retired_attempt(command.attempt_id, committed)
            .await?
        {
            DiscardOutcome::Committed => {
                admission.clear();
                // The re-arm is this event's last step; a failed publication is
                // observed and the next event re-publishes.
                let _ = FleetEngine::new(self)
                    .publish_engine_alarm(central_storage::EngineAlarmPlan::Recompute)
                    .await;
                Ok(EngineAdminPlan {
                    result: EngineAdminResult::EngineDiscarded {},
                    statements: vec![],
                    alarm: AlarmUpdate::Unchanged,
                    committed: true,
                })
            }
            DiscardOutcome::Refused(reason) => {
                let result = refusal(reason);
                statements.extend(retain(&result)?);
                Ok(EngineAdminPlan {
                    result,
                    statements,
                    alarm: AlarmUpdate::Unchanged,
                    committed: false,
                })
            }
        }
    }
}

#[cfg(test)]
#[path = "organization_engine_admin_plans_test.rs"]
mod tests;
