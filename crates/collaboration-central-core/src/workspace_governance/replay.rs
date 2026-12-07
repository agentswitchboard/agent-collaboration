//! The 24-hour organization request log for governance writes
//! (`data-and-access-spec` DA-R7). Each write checks its caller's live
//! authority first, then finds its operation here, then plans and commits once.
use crate::WorkspaceRuntime;
use central_storage::{AlarmUpdate, BatchOutcome, GuardedStatement, StatementBatch, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, stored_values::json};
use serde::{Serialize, de::DeserializeOwned};
use workspace_model::{ActorIdentityId, RequestId, Timestamp};

/// What the request log holds for one operation identifier.
pub(super) enum Retained<Answer> {
    /// Nothing within 24 hours: plan the operation.
    Absent,
    /// The same caller sent the same intent: answer as before.
    Same(Answer),
    /// Another caller or another intent used the identifier.
    Conflict,
}

/// The start of the retention window: rows older than this have expired.
pub(super) fn cutoff(now: Timestamp) -> String {
    (now - chrono::Duration::hours(24)).to_rfc3339()
}

/// The intent digest of one governance request.
pub(super) fn digest(request: &impl Serialize) -> Result<String, StoreFailure> {
    fleet_runtime::workspace_request_log::digest(request)
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn retained_governance_answer<Answer: DeserializeOwned>(
        &self,
        operation: &RequestId,
        actor: &ActorIdentityId,
        digest: &str,
        now: Timestamp,
    ) -> Result<Retained<Answer>, StoreFailure> {
        let rows = self
            .execution
            .statement_host()
            .read(fleet_request_log::lookup_organization_request(
                operation,
                &cutoff(now),
            ))
            .await?;
        let Some(retained) = fleet_request_log::decode_organization_request(&rows)? else {
            return Ok(Retained::Absent);
        };
        if &retained.caller != actor || retained.content_digest != digest {
            return Ok(Retained::Conflict);
        }
        json(&retained.answer, "runtime_request_log.answer").map(Retained::Same)
    }

    /// Commit one governance write and its retained answer in one batch.
    pub(super) async fn commit_governance(
        &self,
        operation: &RequestId,
        actor: &ActorIdentityId,
        digest: &str,
        answer: &impl Serialize,
        now: Timestamp,
        mut statements: Vec<GuardedStatement>,
    ) -> Result<(), StoreFailure> {
        statements.extend(fleet_request_log::retain_organization_request(
            operation,
            actor,
            digest,
            answer,
            &now.to_rfc3339(),
            &cutoff(now),
        )?);
        self.run_governance_batch(statements).await?;
        #[cfg(feature = "test-support")]
        if self.execution.take_lost_reply(operation) {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(())
    }

    /// Apply statements that are not themselves an answered operation, such as
    /// a request expiring as its turn reads it.
    pub(super) async fn run_governance_batch(
        &self,
        statements: Vec<GuardedStatement>,
    ) -> Result<(), StoreFailure> {
        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            })
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(()),
            // The organization turn serializes governance writes, so a moved
            // floor or a duplicate key means the snapshot is stale: no answer.
            BatchOutcome::GuardFailed { .. }
            | BatchOutcome::ConstraintViolated { .. }
            | BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
        }
    }
}
