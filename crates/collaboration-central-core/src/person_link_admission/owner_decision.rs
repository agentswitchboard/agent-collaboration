//! Apply one signed-in Person action across the existing Workspace and Central turns.

use central_link_protocol::{
    CorrelationId, LinkCallRefusal, TypedCallResult,
    owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest, RecordOwnerDecisionRpc},
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::FleetPermission;

use crate::WorkspaceRuntime;
use crate::workspace_governance_store::workspace_access::active_role;

use super::{PersonLinkReply, committed_write_reply, person_call_reply};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_owner_decision(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, OwnerDecisionRequest>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        // Resolve the immutable route before locking. Normal Workspace writes
        // always take the Workspace turn before taking the Central turn. A read
        // takes neither: it answers from one read of the proposal and log.
        let workspace = self
            .owner_decision_workspace(request.body.entry_id())
            .await?;
        let records = matches!(request.body, OwnerDecisionRequest::Record { .. });
        let workspace_turn = match &workspace {
            Some(workspace) if records => Some(
                self.execution
                    .workspace_turns()
                    .take(workspace)
                    .await
                    .before_reply(&completed.turns),
            ),
            Some(_) | None => None,
        };
        let central_turn = if records {
            Some(
                self.execution
                    .take_central_turn()
                    .await
                    .before_reply(&completed.turns),
            )
        } else {
            None
        };
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        if request.target != *connection.organization()
            || !connection.client_type().allows_approval()
            || !connection.permits(FleetPermission::JoinAnyWorkspace)
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        // The Owner witnesses only inside a workspace they are an active
        // member of. A proposal elsewhere answers exactly like a missing one,
        // on read, record and replay alike (DA-R10).
        let visible = match &workspace {
            Some(workspace) => self.owner_sees_workspace(connection, workspace).await?,
            None => false,
        };
        let (Some(workspace), true) = (workspace, visible) else {
            return committed_write_reply::<RecordOwnerDecisionRpc>(
                correlation,
                request.target,
                Ok(OwnerDecisionReply::NotFound {}),
            );
        };
        let (proposer, proposal) = self
            .read_owner_decision_proposal(request.body.entry_id())
            .await?
            .filter(|(_, stored)| stored.proposal.workspace_id == workspace)
            .ok_or_else(|| {
                fleet_runtime_ports::workspace_decode_error::corrupt(
                    "owner decision workspace routing",
                )
            })?;
        #[cfg(feature = "test-support")]
        let retained_entry = proposal.proposal.entry_id.clone();
        let result = self
            .apply_owner_decision_held(proposer, proposal, &request.body, connection.person())
            .await;
        drop(central_turn);
        drop(workspace_turn);
        if records {
            #[cfg(feature = "test-support")]
            {
                let request_id = retained_entry.as_str().parse().map_err(|_| {
                    fleet_runtime_ports::workspace_decode_error::corrupt(
                        "owner decision replay key",
                    )
                })?;
                if matches!(result, Ok(OwnerDecisionReply::Recorded { .. }))
                    && self.execution.take_lost_reply(&request_id)
                {
                    completed.committed = true;
                    return Err(StoreFailure::AnswerLost);
                }
            }
            completed.committed = true;
        }
        committed_write_reply::<RecordOwnerDecisionRpc>(correlation, request.target, result)
    }

    /// The Owner is an active member of the proposal's workspace.
    async fn owner_sees_workspace(
        &self,
        connection: &PersonSocketAttachment,
        workspace: &workspace_ids::WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        Ok(active_role(
            self.execution.statement_host(),
            connection.organization().as_str(),
            workspace,
            connection.person(),
        )
        .await?
        .is_some())
    }
}
