//! The MCP control plane over Central's store: one organization, its injected
//! id source, and the one-batch commit every change rides on. Callers hold the
//! organization turn and pass the injected clock's `now`.
use central_engine_model::InstanceKey;
use central_storage::{
    AlarmUpdate, BatchOutcome, EngineAlarmPlan, GuardedStatement, StatementBatch, StoreFailure,
};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, IdSource};
use workspace_model::Timestamp;

/// Central's MCP control plane for one organization.
pub struct McpControlPlane<'plane, Host: CentralStore> {
    pub(crate) host: &'plane Host,
    ids: &'plane dyn IdSource,
    pub(crate) organization: &'plane OrganizationId,
}

/// Whether a batch committed, or a guard found the rows moved under it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Committed {
    Applied,
    /// A CAS, unique key or foreign key refused it; nothing changed.
    Raced,
}

impl<'plane, Host: CentralStore> McpControlPlane<'plane, Host> {
    pub fn new(
        host: &'plane Host,
        ids: &'plane dyn IdSource,
        organization: &'plane OrganizationId,
    ) -> Self {
        Self {
            host,
            ids,
            organization,
        }
    }

    /// Mint one UUIDv7 from the injected id source.
    pub(crate) fn mint<T: TryFrom<String>>(&self) -> Result<T, StoreFailure> {
        T::try_from(self.ids.new_id().to_string()).map_err(|_| corrupt("minted id"))
    }

    /// Commit `statements` in one transaction. A batch that publishes due
    /// entries recomputes the Engine alarm in the same transaction.
    pub(crate) async fn commit(
        &self,
        statements: Vec<GuardedStatement>,
        recompute_alarm: bool,
    ) -> Result<Committed, StoreFailure> {
        let alarm = if recompute_alarm {
            AlarmUpdate::Engine(EngineAlarmPlan::Recompute)
        } else {
            AlarmUpdate::Unchanged
        };
        match self
            .host
            .run_batch(StatementBatch { statements, alarm })
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(Committed::Applied),
            BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. } => {
                Ok(Committed::Raced)
            }
            BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
        }
    }
}

/// The due projection change for one approval or operation deadline: publish
/// it at `due_ms`, or remove it once the row no longer waits.
pub(crate) fn plan_due_entry(
    kind: DueKind,
    subject: &str,
    due_ms: Option<i64>,
    now: Timestamp,
) -> Result<Vec<GuardedStatement>, StoreFailure> {
    let key = DueItemKey {
        kind,
        subject: InstanceKey(subject.to_owned()),
    };
    let change = match due_ms {
        Some(due_ms) => DueTableChange::PublishItem(DueOwnerTiming::at(
            key,
            chrono::DateTime::from_timestamp_millis(due_ms)
                .ok_or_else(|| corrupt("engine_due_entries.timestamp"))?,
        )?),
        None => DueTableChange::RemoveItem(key),
    };
    plan_due_table_change(&change, now)
}
