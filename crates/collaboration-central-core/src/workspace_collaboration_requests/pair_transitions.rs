//! Accept and Revoke on one stored bilateral collaboration, by the admitted
//! acting workspace (`workspace-collaboration/DEL-01`, `DEL-04`;
//! `data-and-access-spec` DA-R2). The record is visible only to its two
//! workspaces: a collaboration the acting workspace is not a party to answers
//! exactly like one that does not exist, before any record-specific refusal.
use crate::WorkspaceRuntime;
use crate::workspace_collaboration_store as store;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_ids::{RequestId, WorkspaceCollaborationId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation,
    WorkspaceCollaborationRefusal,
};
use workspace_rules::workspace_collaboration_machine::{
    WorkspaceCollaborationEvent, WorkspaceCollaborationMachine, WorkspaceCollaborationRecord,
};

type Planned = Result<
    Result<(Vec<GuardedStatement>, WorkspaceCollaborationAnswer), WorkspaceCollaborationRefusal>,
    StoreFailure,
>;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn plan_accept_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        collaboration_id: WorkspaceCollaborationId,
        accepting_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Planned {
        let existing = match self
            .read_visible_collaboration(collaboration_id, &accepting_workspace_id)
            .await?
        {
            Ok(existing) => existing,
            Err(hidden) => return Ok(Err(hidden)),
        };
        let event = WorkspaceCollaborationEvent::Accept {
            caller,
            accepting_workspace_id,
            at: now,
        };
        Ok(transition(&existing, event).map(|(statement, next)| {
            (
                vec![statement],
                WorkspaceCollaborationAnswer::Accepted {
                    request_id,
                    collaboration: Box::new(next.to_view()),
                },
            )
        }))
    }

    pub(super) async fn plan_revoke_held(
        &self,
        request_id: RequestId,
        caller: CollaborationCaller,
        collaboration_id: WorkspaceCollaborationId,
        revoking_workspace_id: WorkspaceId,
        now: Timestamp,
    ) -> Planned {
        let existing = match self
            .read_visible_collaboration(collaboration_id, &revoking_workspace_id)
            .await?
        {
            Ok(existing) => existing,
            Err(hidden) => return Ok(Err(hidden)),
        };
        let event = WorkspaceCollaborationEvent::Revoke {
            caller,
            revoking_workspace_id,
            at: now,
        };
        Ok(transition(&existing, event).map(|(statement, next)| {
            (
                vec![statement],
                WorkspaceCollaborationAnswer::Revoked {
                    request_id,
                    collaboration: Box::new(next.to_view()),
                },
            )
        }))
    }

    /// The pre-replay scope guard (`data-and-access-spec` DA-R7): an Accept or
    /// Revoke whose acting workspace is not a party to the collaboration, or
    /// whose collaboration does not exist, answers `CollaborationNotFound`
    /// before the 24-hour request log is consulted, so a retained operation ID
    /// never reveals itself to an out-of-scope caller. `None` for every other
    /// operation and for an in-scope Accept or Revoke.
    pub(super) async fn collaboration_scope_refusal(
        &self,
        operation: &WorkspaceCollaborationOperation,
    ) -> Result<Option<WorkspaceCollaborationRefusal>, StoreFailure> {
        let (collaboration_id, acting) = match operation {
            WorkspaceCollaborationOperation::Accept {
                collaboration_id,
                accepting_workspace_id,
                ..
            } => (collaboration_id, accepting_workspace_id),
            WorkspaceCollaborationOperation::Revoke {
                collaboration_id,
                revoking_workspace_id,
                ..
            } => (collaboration_id, revoking_workspace_id),
            _ => return Ok(None),
        };
        Ok(self
            .read_visible_collaboration(collaboration_id.clone(), acting)
            .await?
            .err())
    }

    /// The stored collaboration if `acting` is one of its two workspaces;
    /// otherwise the same refusal a missing ID gets.
    async fn read_visible_collaboration(
        &self,
        collaboration_id: WorkspaceCollaborationId,
        acting: &WorkspaceId,
    ) -> Result<Result<WorkspaceCollaborationRecord, WorkspaceCollaborationRefusal>, StoreFailure>
    {
        let existing =
            store::read_collaboration_by_id(self.execution.statement_host(), &collaboration_id)
                .await?;
        Ok(match existing {
            Some(record) if record.pair().contains(acting) => Ok(record),
            Some(_) | None => {
                Err(WorkspaceCollaborationRefusal::CollaborationNotFound { collaboration_id })
            }
        })
    }
}

/// Apply one transition to a visible record and plan its guarded update.
fn transition(
    existing: &WorkspaceCollaborationRecord,
    event: WorkspaceCollaborationEvent,
) -> Result<(GuardedStatement, WorkspaceCollaborationRecord), WorkspaceCollaborationRefusal> {
    let previous_state = existing.state();
    WorkspaceCollaborationMachine::apply(existing, event)
        .map(|(next, _effects)| {
            (
                store::plan_update_collaboration_transition(&next, previous_state),
                next,
            )
        })
        .map_err(Into::into)
}
