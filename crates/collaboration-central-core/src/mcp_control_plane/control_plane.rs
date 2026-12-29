//! The MCP control plane over Central's store: one organization, its injected
//! id source, and the one-batch commit every change rides on. Callers hold the
//! organization turn and pass the injected clock's `now`. A person write's
//! answer rides in that same batch into the organization request log.
use crate::organization_request_replay::retention_statements;
use central_engine_model::InstanceKey;
use central_link_protocol::mcp_control_plane_rpc::McpPersonReply;
use central_storage::{BatchOutcome, GuardedStatement, StoreFailure};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, plan_due_table_change};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, IdSource};
use fleet_workspace_access::ActorIdentityPlan;
use std::sync::Mutex;
use workspace_model::{RequestId, Timestamp};

/// Central's MCP control plane for one organization.
pub struct McpControlPlane<'plane, Host: CentralStore> {
    pub(crate) host: &'plane Host,
    live_changes: Option<&'plane crate::LiveChanges>,
    pass: Option<&'plane fleet_engine::RunningPass>,
    ids: &'plane dyn IdSource,
    pub(crate) organization: &'plane OrganizationId,
    /// The person write in progress, retained with its answer in the batch
    /// that commits it.
    person_write: Mutex<Option<PersonWrite>>,
}

/// One person write's request-log identity and, once known, its answer.
pub(super) struct PersonWrite {
    pub operation: RequestId,
    pub actor: ActorIdentityPlan,
    pub digest: String,
    pub now: Timestamp,
    pub answer: Option<McpPersonReply>,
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
            live_changes: None,
            pass: None,
            ids,
            organization,
            person_write: Mutex::new(None),
        }
    }

    pub(crate) fn with_live_changes(mut self, changes: &'plane crate::LiveChanges) -> Self {
        self.live_changes = Some(changes);
        self
    }

    pub(super) async fn commit_tool_approval(
        &self,
        plan: impl Into<fleet_engine::DueWritePlan>,
    ) -> Result<Committed, StoreFailure> {
        let result = self.commit(plan).await?;
        if result == Committed::Applied
            && let Some(changes) = self.live_changes
        {
            if self.pass.is_some() {
                changes.mark_due_approval_committed();
            } else {
                changes.mark_committed(central_link_protocol::LiveTopic::Approvals);
            }
        }
        Ok(result)
    }

    pub(crate) fn for_sweep(mut self, pass: Option<&'plane fleet_engine::RunningPass>) -> Self {
        self.pass = pass;
        self
    }

    /// Mint one UUIDv7 from the injected id source.
    pub(crate) fn mint<T: TryFrom<String>>(&self) -> Result<T, StoreFailure> {
        T::try_from(self.ids.new_id().to_string()).map_err(|_| corrupt("minted id"))
    }

    /// Open (`Some`) or close (`None`) the person write in progress.
    pub(super) fn set_person_write(&self, write: Option<PersonWrite>) -> Result<(), StoreFailure> {
        *self
            .person_write
            .lock()
            .map_err(|_| corrupt("mcp person write"))? = write;
        Ok(())
    }

    /// The answer the person write in progress gives if its next batch
    /// commits. Called right before that batch; outside a person write (a
    /// portal call, a sweep) it does nothing.
    pub(crate) fn stage_person_answer(&self, answer: &McpPersonReply) -> Result<(), StoreFailure> {
        if let Some(write) = self
            .person_write
            .lock()
            .map_err(|_| corrupt("mcp person write"))?
            .as_mut()
        {
            write.answer = Some(answer.clone());
        }
        Ok(())
    }

    /// The staged person write's actor and request-log rows, taken once.
    fn take_staged_retention(&self) -> Result<Vec<GuardedStatement>, StoreFailure> {
        let mut slot = self
            .person_write
            .lock()
            .map_err(|_| corrupt("mcp person write"))?;
        if !slot.as_ref().is_some_and(|write| write.answer.is_some()) {
            return Ok(Vec::new());
        }
        let Some(PersonWrite {
            operation,
            actor,
            digest,
            now,
            answer: Some(answer),
        }) = slot.take()
        else {
            return Ok(Vec::new());
        };
        let mut statements = actor.statements;
        statements.extend(retention_statements(
            &operation,
            &actor.actor,
            &digest,
            &answer,
            now,
        )?);
        Ok(statements)
    }

    /// Commit `statements` in one transaction. A batch that publishes due
    /// entries recomputes the Engine alarm in the same transaction. A staged
    /// person write's answer is retained in this same batch, so it commits
    /// with the write or not at all.
    pub(crate) async fn commit(
        &self,
        plan: impl Into<fleet_engine::DueWritePlan>,
    ) -> Result<Committed, StoreFailure> {
        let mut statements = plan.into();
        statements.extend(self.take_staged_retention()?);
        match self.host.run_batch(statements.finish(self.pass)).await? {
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
) -> Result<fleet_engine::DueWritePlan, StoreFailure> {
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
