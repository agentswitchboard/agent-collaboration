//! The 24-hour organization request log for governance writes
//! (`data-and-access-spec` DA-R7). Each write checks its caller's live
//! authority first, then finds its operation here, then plans and commits once.
//! The log's replay itself is `organization_request_replay`, shared with the
//! MCP control plane's person writes.
use crate::WorkspaceRuntime;
use crate::organization_request_replay::{retained_answer, retention_statements};
use central_storage::{AlarmUpdate, BatchOutcome, GuardedStatement, StatementBatch, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use serde::{Serialize, de::DeserializeOwned};
use workspace_model::{ActorIdentityId, RequestId, Timestamp};

pub(super) use crate::organization_request_replay::{Retained, digest};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn retained_governance_answer<Answer: DeserializeOwned>(
        &self,
        operation: &RequestId,
        actor: &ActorIdentityId,
        digest: &str,
        now: Timestamp,
    ) -> Result<Retained<Answer>, StoreFailure> {
        retained_answer(
            self.execution.statement_host(),
            operation,
            actor,
            digest,
            now,
        )
        .await
    }

    /// Commit one governance write and its retained answer in one batch.
    #[expect(
        clippy::too_many_arguments,
        reason = "each caller declares its post-commit topics"
    )]
    pub(super) async fn commit_governance(
        &self,
        operation: &RequestId,
        actor: &ActorIdentityId,
        digest: &str,
        answer: &impl Serialize,
        now: Timestamp,
        mut statements: Vec<GuardedStatement>,
        topics: central_link_protocol::LiveTopicSet,
    ) -> Result<(), StoreFailure> {
        statements.extend(retention_statements(operation, actor, digest, answer, now)?);
        self.run_governance_batch(statements, topics).await?;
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
        topics: central_link_protocol::LiveTopicSet,
    ) -> Result<(), StoreFailure> {
        match self
            .execution
            .statement_host()
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            })
            .await
        {
            Ok(BatchOutcome::Applied { .. }) => {
                for topic in topics.topics() {
                    self.live_changes.mark_committed(topic);
                }
                Ok(())
            }
            Err(StoreFailure::AnswerLost) => {
                for topic in topics.topics() {
                    self.live_changes.mark_committed(topic);
                }
                Err(StoreFailure::AnswerLost)
            }
            // The organization turn serializes governance writes, so a moved
            // floor or a duplicate key means the snapshot is stale: no answer.
            Ok(
                BatchOutcome::GuardFailed { .. }
                | BatchOutcome::ConstraintViolated { .. }
                | BatchOutcome::StatementRejected { .. },
            ) => Err(StoreFailure::Unavailable),
            Err(error) => Err(error),
        }
    }
}
