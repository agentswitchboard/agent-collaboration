//! Workspace turn precedes central commit; durable deadlines precede workspace writes.
use crate::{
    WorkspaceRuntime, central_statement_values::applied, engine::query_registry::alarm_update,
};
use central_storage::{GuardedStatement, SqlValue, Statement, StatementBatch, StoreFailure};
use fleet_contracts::LegacyUnitOutcome;
use fleet_runtime_ports::stored_values::format_utc_millis;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_runtime_ports::{
    guarded_statements::{exact, text},
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_model::{ChangePosition, Timestamp, WorkspaceId};

pub(crate) const DRAIN_PAGE_LIMIT: usize = 250;

#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DrainResult {
    pub through: ChangePosition,
    pub notices_queued: usize,
    pub window_items_added: usize,
    pub skipped_recipients: usize,
}
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The caller holds central admission through this deadline and the workspace batch.
    pub(crate) async fn preset_workspace_drain_held(
        &self,
        workspace: &WorkspaceId,
        now: Timestamp,
        confirmation: Option<GuardedStatement>,
    ) -> Result<(), StoreFailure> {
        let due = now
            .checked_add_signed(chrono::Duration::seconds(5))
            .filter(|due| central_engine_model::supported_time(*due))
            .ok_or_else(|| corrupt("drain_due_at"))?;
        let drain = exact(
            "INSERT INTO mail_workspace_drains(workspace_id,drained_through_position,drain_due_at,created_at,updated_at) VALUES (?,0,?,?,?) ON CONFLICT(workspace_id) DO UPDATE SET drain_due_at=COALESCE(mail_workspace_drains.drain_due_at,excluded.drain_due_at),updated_at=excluded.updated_at",
            vec![
                text(workspace),
                text(format_utc_millis(due)),
                text(format_utc_millis(now)),
                text(format_utc_millis(now)),
            ],
        );
        applied(
            self.execution
                .statement_host()
                .run_batch(StatementBatch {
                    statements: confirmation.into_iter().chain([drain]).collect(),
                    alarm: alarm_update(),
                })
                .await?,
        )
    }
    pub async fn drain_workspace(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<DrainResult, StoreFailure> {
        let _turn = self.execution.workspace_turns().take(workspace).await;
        self.drain_workspace_held(workspace)
            .await
            .map_err(LegacyUnitOutcome::into_request_failure)
    }
    pub(crate) async fn drain_workspace_held(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<DrainResult, LegacyUnitOutcome> {
        self.commit_workspace_drain(workspace).await
    }

    /// A request owns one workspace's immediate drain, not the whole unit's
    /// success. Its durable answer survives a failed notice delivery.
    pub(crate) async fn drain_after_request(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<(), StoreFailure> {
        use central_engine_model::{InstanceKey, MachineKind, RetirementThreshold};
        use fleet_contracts::{ControlGate, EngineSubject, FailureOutcome};
        use fleet_engine::FleetEngine;
        let subject = EngineSubject {
            kind: MachineKind("legacy_workspace_drains"),
            key: InstanceKey("all".into()),
        };
        match FleetEngine::new(self)
            .check_attempt_control_gate(&subject, RetirementThreshold::NOTICE_UNITS)
            .await
        {
            ControlGate::Run(_) => {}
            ControlGate::Skip | ControlGate::Uncertain => return Ok(()),
            ControlGate::CentralDown(failure) => {
                FleetEngine::new(self).observe_engine_store_down(&subject, failure);
                return Ok(());
            }
        }
        #[cfg(feature = "test-support")]
        self.execution
            .count_legacy_invocation(|count| count.request_drains += 1);
        match self.drain_workspace_held(workspace).await {
            Ok(_) => Ok(()),
            Err(LegacyUnitOutcome::CentralDown(failure)) => {
                FleetEngine::new(self).observe_engine_store_down(&subject, failure);
                Ok(())
            }
            Err(outcome) => {
                let outcome = outcome.in_workspace(workspace);
                if let Some(class) = outcome.failure_class()
                    && let FailureOutcome::StoreDown(failure) = FleetEngine::new(self)
                        .record_control_attempt_failure_for_workspaces(
                            &subject,
                            class,
                            RetirementThreshold::NOTICE_UNITS,
                            outcome.affected_workspaces(),
                        )
                        .await
                {
                    FleetEngine::new(self).observe_engine_store_down(&subject, failure);
                }
                Ok(())
            }
        }
    }
    async fn commit_workspace_drain(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<DrainResult, LegacyUnitOutcome> {
        let cursor = self.execution.statement_host()
            .read(Statement {
                sql: "SELECT drained_through_position FROM mail_workspace_drains WHERE workspace_id=?",
                args: vec![text(workspace)],
            })
            .await?;
        let Some(row) = cursor.rows.first() else {
            return Ok(DrainResult::default());
        };
        let through: ChangePosition = match column(&cursor, row, "drained_through_position")? {
            SqlValue::Integer(value) => u64::try_from(value.get())
                .ok()
                .and_then(|value| ChangePosition::try_from(value).ok())
                .ok_or_else(|| corrupt("mail_workspace_drains.drained_through_position"))?,
            _ => return Err(corrupt("mail_workspace_drains.drained_through_position").into()),
        };
        let rows = WorkspaceRows::decode(
            self.execution
                .read_workspace(
                    workspace,
                    Statement {
                        sql: include_str!("workspace_sql/drain.sql"),
                        args: vec![position_value(through)?, limit_value(DRAIN_PAGE_LIMIT)?],
                    },
                )
                .await
                .map_err(|failure| match failure {
                    StoreFailure::Unavailable | StoreFailure::AlarmUnpublishable { .. } => {
                        LegacyUnitOutcome::RemoteUnavailable {
                            workspaces: vec![workspace.clone()],
                        }
                    }
                    failure @ (StoreFailure::Corrupt { .. } | StoreFailure::AnswerLost) => {
                        failure.into()
                    }
                })?,
        )?;
        let now = self.execution.now()?;
        let page_max = rows.changes.iter().map(|change| change.position).max();
        let (next_through, next_due) =
            plan_drain_cursor_advance(through, rows.high_water, page_max, now)?;
        let _central = self.execution.take_central_turn().await;

        let fleet_notices::WorkspaceNoticePlan {
            mut statements,
            window_items_added,
            skipped_recipients,
        } = fleet_notices::plan_workspace_notices_held(
            &self.execution,
            &crate::notice_mailbox::NoticeMailbox(&self.execution),
            workspace,
            &rows,
            now,
        )
        .await?;
        let result = DrainResult {
            through: next_through,
            window_items_added,
            skipped_recipients,
            ..DrainResult::default()
        };
        statements.push(exact(
            "UPDATE mail_workspace_drains SET drained_through_position=?,drain_due_at=?,updated_at=? WHERE workspace_id=? AND drained_through_position=?",
            vec![
                position_value(next_through)?,
                next_due.map_or(SqlValue::Null, |due| text(format_utc_millis(due))),
                text(format_utc_millis(now)),
                text(workspace),
                position_value(through)?,
            ],
        ));
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached(workspace, fleet_runtime::PausePoint::BeforeDrainCommit)
            .await;
        LegacyUnitOutcome::batch(
            self.execution
                .statement_host()
                .run_batch(StatementBatch {
                    statements,
                    alarm: alarm_update(),
                })
                .await,
        )?;
        #[cfg(feature = "test-support")]
        {
            self.execution
                .pause_points()
                .reached(workspace, fleet_runtime::PausePoint::AfterDrainCommit)
                .await;
            self.execution
                .pause_points()
                .reached(workspace, fleet_runtime::PausePoint::AfterNoticesCommitted)
                .await;
        }
        Ok(result)
    }
    pub(crate) async fn drain_due_workspaces(
        &self,
        now: Timestamp,
    ) -> Result<usize, LegacyUnitOutcome> {
        let rows=self.execution.statement_host().read(Statement{sql:"SELECT workspace_id,drain_due_at FROM mail_workspace_drains WHERE drain_due_at IS NOT NULL",args:vec![]}).await?;
        let mut workspaces = vec![];
        for row in &rows.rows {
            let workspace: WorkspaceId = parse(
                string(&rows, row, "workspace_id")?,
                "mail_workspace_drains.workspace_id",
            )?;
            let due: Timestamp = parse_time(
                string(&rows, row, "drain_due_at")?,
                "mail_workspace_drains.drain_due_at",
            )?;
            if due <= now {
                workspaces.push(workspace);
            }
        }
        let mut count = 0;
        let mut outcome = LegacyUnitOutcome::Done;
        for workspace in workspaces {
            // P5 change 6: a workspace whose turn another request holds is skipped
            // for this batch, not a failure; its drain_due_at stays, and the holder's
            // own drain or a later batch drains it.
            let Some(_turn) = self.execution.workspace_turns().try_take(&workspace) else {
                continue;
            };
            match self.commit_workspace_drain(&workspace).await {
                Ok(_) => count += 1,
                Err(error) => {
                    outcome = outcome.combine(error.in_workspace(&workspace));
                    if matches!(outcome, LegacyUnitOutcome::CentralDown(_)) {
                        break;
                    }
                }
            }
        }
        // The unit succeeds when every workspace is Done, Superseded or Uncertain
        // (P5); committed workspaces stay counted.
        match outcome {
            LegacyUnitOutcome::Done
            | LegacyUnitOutcome::Superseded
            | LegacyUnitOutcome::Uncertain => Ok(count),
            failure @ (LegacyUnitOutcome::RemoteUnavailable { .. }
            | LegacyUnitOutcome::Corrupt { .. }
            | LegacyUnitOutcome::Rejected { .. }
            | LegacyUnitOutcome::ConstraintViolated { .. }
            | LegacyUnitOutcome::CentralDown(_)) => Err(failure),
        }
    }
}

fn parse<T: std::str::FromStr>(value: &str, field: &str) -> Result<T, StoreFailure> {
    value.parse().map_err(|_| corrupt(field))
}
fn parse_time(value: &str, field: &str) -> Result<Timestamp, StoreFailure> {
    let time: Timestamp = parse(value, field)?;
    if !central_engine_model::supported_time(time) {
        return Err(corrupt(field));
    }
    Ok(time)
}
fn position_value(position: ChangePosition) -> Result<SqlValue, StoreFailure> {
    let value = i64::try_from(position.get()).map_err(|_| corrupt("position"))?;
    Ok(SqlValue::Integer(
        value.try_into().map_err(|_| corrupt("position"))?,
    ))
}

fn limit_value(limit: usize) -> Result<SqlValue, StoreFailure> {
    let value = i64::try_from(limit).map_err(|_| corrupt("drain limit"))?;
    Ok(SqlValue::Integer(
        value.try_into().map_err(|_| corrupt("drain limit"))?,
    ))
}

fn plan_drain_cursor_advance(
    through: ChangePosition,
    high_water: ChangePosition,
    page_max: Option<ChangePosition>,
    now: Timestamp,
) -> Result<(ChangePosition, Option<Timestamp>), StoreFailure> {
    if high_water < through {
        return Err(corrupt("mail_workspace_drains.drained_through_position"));
    }
    match page_max {
        None if high_water == through => Ok((through, None)),
        Some(last) if last > through && last <= high_water => {
            Ok((last, (last < high_water).then_some(now)))
        }
        None | Some(_) => Err(corrupt("workspace_changes.position")),
    }
}

#[cfg(test)]
#[path = "workspace_drain_test.rs"]
mod tests;
