//! Workspace turn precedes central commit; durable deadlines precede workspace writes.
use crate::{WorkspaceRuntime, central_statement_values::applied};
use central_engine_model::{InstanceKey, MachineKind, RetirementThreshold};
use central_storage::{GuardedStatement, SqlValue, Statement, StatementBatch, StoreFailure};
use fleet_contracts::{AlarmResult, EngineSubject, LegacyUnitOutcome};
use fleet_engine::{
    DueItemKey, DueKind, DueOwnerTiming, DueTableChange, FleetEngine, WholeUnitOutcome,
    plan_due_table_change,
};
use fleet_runtime_ports::stored_values::format_utc_millis;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_runtime_ports::{
    guarded_statements::{any, exact, text},
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_model::{ChangePosition, Timestamp, WorkspaceId};

pub(crate) const DRAIN_PAGE_LIMIT: usize = 250;
pub const WORKSPACE_DRAIN_KIND: MachineKind =
    MachineKind(central_engine_model::DueListKind::WorkspaceDrains.machine_kind());

pub(crate) fn drain_due_key(workspace: &WorkspaceId) -> DueItemKey {
    DueItemKey {
        kind: DueKind::WorkspaceDrain,
        subject: InstanceKey(workspace.to_string()),
    }
}

fn plan_workspace_drain_preset(
    workspace: &WorkspaceId,
    now: Timestamp,
    confirmation: Option<GuardedStatement>,
) -> Result<StatementBatch, StoreFailure> {
    let due = now
        .checked_add_signed(chrono::Duration::seconds(5))
        .filter(|due| central_engine_model::supported_time(*due))
        .ok_or_else(|| corrupt("drain_due_at"))?;
    let drain = any(
        "INSERT INTO mail_workspace_drains(workspace_id,drained_through_position,drain_due_at,created_at,updated_at) VALUES (?,0,?,?,?) ON CONFLICT(workspace_id) DO UPDATE SET drain_due_at=excluded.drain_due_at,updated_at=excluded.updated_at WHERE mail_workspace_drains.drain_due_at IS NULL",
        vec![
            text(workspace),
            text(format_utc_millis(due)),
            text(format_utc_millis(now)),
            text(format_utc_millis(now)),
        ],
    );

    // PublishInsertedItem reads changes() from the immediately preceding upsert.
    let statements: Vec<_> = confirmation.into_iter().chain([drain]).collect();
    let mut statements = fleet_engine::DueWritePlan::from(statements);
    statements.append(plan_due_table_change(
        &DueTableChange::PublishInsertedItem(DueOwnerTiming::at(drain_due_key(workspace), due)?),
        now,
    )?);
    Ok(statements.into_batch())
}

#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DrainResult {
    pub through: ChangePosition,
    pub notices_queued: usize,
    pub window_items_added: usize,
    pub skipped_recipients: usize,
    pub unresolved_recipients: usize,
    pub unreadable_recipients: usize,
    pub expired_changes: usize,
}
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) fn workspace_drain_subject(key: InstanceKey) -> EngineSubject {
        EngineSubject {
            kind: WORKSPACE_DRAIN_KIND,
            key,
        }
    }

    /// The caller holds central admission through this deadline and the workspace batch.
    pub(crate) async fn preset_workspace_drain_held(
        &self,
        workspace: &WorkspaceId,
        now: Timestamp,
        confirmation: Option<GuardedStatement>,
    ) -> Result<(), StoreFailure> {
        let batch = plan_workspace_drain_preset(workspace, now, confirmation)?;
        applied(self.execution.statement_host().run_batch(batch).await?)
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
        let cursor = self.read_drain_cursor(workspace).await?;
        let Some(row) = cursor.rows.first() else {
            return Ok(DrainResult::default());
        };
        self.commit_workspace_drain(workspace, drain_position(&cursor, row)?, None)
            .await
            .map(Option::unwrap_or_default)
    }

    /// A committed reply survives a failed notice delivery.
    pub(crate) async fn drain_after_request(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<(), StoreFailure> {
        let subject = Self::workspace_drain_subject(InstanceKey(workspace.to_string()));
        FleetEngine::new(self)
            .run_attempt_controlled_unit(&subject, RetirementThreshold::NOTICE_UNITS, async |_| {
                #[cfg(feature = "test-support")]
                self.execution
                    .count_legacy_invocation(|count| count.request_drains += 1);
                self.drain_workspace_held(workspace)
                    .await
                    .map_err(|error| error.in_workspace(workspace))?;
                Ok(WholeUnitOutcome::Completed(AlarmResult::default()))
            })
            .await;
        Ok(())
    }

    async fn read_drain_cursor(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<central_storage::ReadOutcome, StoreFailure> {
        self.execution.statement_host().read(Statement {
            sql: "SELECT drained_through_position, drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![text(workspace)],
        }).await
    }

    async fn commit_workspace_drain(
        &self,
        workspace: &WorkspaceId,
        through: ChangePosition,
        pass: Option<&fleet_engine::RunningPass>,
    ) -> Result<Option<DrainResult>, LegacyUnitOutcome> {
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
        let expired_through = now
            .checked_sub_signed(fleet_mail::message_deadline::SYSTEM_MESSAGE_DELIVERY_WINDOW)
            .ok_or_else(|| corrupt("workspace notice cutoff"))?;
        #[cfg(feature = "test-support")]
        let expired_through = self
            .execution
            .test_faults()
            .notice_cutoff()
            .unwrap_or(expired_through);
        let rest_due = pass.map_or(now, fleet_engine::RunningPass::started);
        let page_max = rows.changes.iter().map(|change| change.position).max();
        let (next_through, next_due) =
            plan_drain_cursor_advance(through, rows.high_water, page_max, rest_due)?;
        let _lane = match pass {
            None => None,
            Some(pass) => Some(pass.central_lane().await),
        };
        let _central = match pass {
            None => self.execution.take_central_turn().await,
            Some(pass) => match self.execution.take_or_watch_central_turn() {
                Ok(guard) => guard,
                Err(signal) => {
                    pass.set_aside(signal);
                    return Ok(None);
                }
            },
        };

        let fleet_notices::WorkspaceNoticePlan {
            mut statements,
            window_items_added,
            skipped_recipients,
            unresolved_recipients,
            unreadable_recipients,
            expired_changes,
        } = fleet_notices::plan_workspace_notices_held(
            &self.execution,
            &crate::notice_mailbox::NoticeMailbox(&self.execution),
            workspace,
            &rows,
            now,
            expired_through,
        )
        .await?;
        let result = DrainResult {
            through: next_through,
            window_items_added,
            skipped_recipients,
            unresolved_recipients,
            unreadable_recipients,
            expired_changes,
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
        let key = drain_due_key(workspace);
        let change = match next_due {
            Some(due) => DueTableChange::PublishItem(DueOwnerTiming::at(key, due)?),
            None => DueTableChange::RemoveItem(key),
        };
        // Only the gate can clear the attempt it observed before this commit.
        statements.append(plan_due_table_change(&change, now)?);
        // The request's own page replaces its speculative five-second preset
        // with the exact remaining deadline, even when no window was opened.
        if pass.is_none() {
            statements.require_recompute();
        }
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached(workspace, fleet_runtime::PausePoint::BeforeDrainCommit)
            .await;
        LegacyUnitOutcome::batch(
            self.execution
                .statement_host()
                .run_batch(statements.finish(pass))
                .await,
        )?;
        if let (Some(pass), Some(_)) = (pass, next_due) {
            pass.next_page_is_due();
        }
        if unresolved_recipients != 0 || unreadable_recipients != 0 || expired_changes != 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::WorkspaceNoticeSkips {
                    workspace: workspace.clone(),
                    unresolved: unresolved_recipients,
                    unreadable: unreadable_recipients,
                    expired: expired_changes,
                });
        }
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
        Ok(Some(result))
    }
    /// The caller holds the workspace turn, so a stale entry cannot race a new preset.
    pub(crate) async fn drain_one_due_workspace(
        &self,
        workspace: &WorkspaceId,
        pass: &fleet_engine::RunningPass,
    ) -> Result<Option<bool>, LegacyUnitOutcome> {
        let cursor = self.read_drain_cursor(workspace).await?;
        if let Some(row) = cursor.rows.first()
            && !matches!(column(&cursor, row, "drain_due_at")?, SqlValue::Null)
        {
            // The projection includes retry timing. Still reject a damaged owner deadline.
            let due = parse_time(
                string(&cursor, row, "drain_due_at")?,
                "mail_workspace_drains.drain_due_at",
            )?;
            if due > self.execution.now()? {
                return Ok(None);
            }
            return self
                .commit_workspace_drain(workspace, drain_position(&cursor, row)?, Some(pass))
                .await
                .map(|done| done.map(|_| true));
        }

        let _lane = pass.central_lane().await;
        let _central = match self.execution.take_or_watch_central_turn() {
            Ok(guard) => guard,
            Err(signal) => {
                pass.set_aside(signal);
                return Ok(None);
            }
        };
        let key = drain_due_key(workspace);
        let mut statements = plan_due_table_change(
            &DueTableChange::RemoveItem(key.clone()),
            self.execution.now()?,
        )?;
        statements.push(fleet_engine::plan_due_item_attempt_clear(&key));
        LegacyUnitOutcome::batch(
            self.execution
                .statement_host()
                .run_batch(statements.finish(Some(pass)))
                .await,
        )?;
        pass.made_progress();
        Ok(Some(false))
    }
}

fn drain_position(
    cursor: &central_storage::ReadOutcome,
    row: &[SqlValue],
) -> Result<ChangePosition, StoreFailure> {
    let through: ChangePosition = match column(cursor, row, "drained_through_position")? {
        SqlValue::Integer(value) => u64::try_from(value.get())
            .ok()
            .and_then(|value| ChangePosition::try_from(value).ok())
            .ok_or_else(|| corrupt("mail_workspace_drains.drained_through_position"))?,
        _ => return Err(corrupt("mail_workspace_drains.drained_through_position")),
    };

    Ok(through)
}

fn parse_time(value: &str, field: &str) -> Result<Timestamp, StoreFailure> {
    let time: Timestamp = value.parse().map_err(|_| corrupt(field))?;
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

#[cfg(test)]
#[path = "workspace_drain_query_test.rs"]
mod query_tests;
