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

use super::{PersonLinkReply, committed_write_reply, person_call_reply};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_owner_decision(
        &self,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, OwnerDecisionRequest>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        // Resolve the immutable route before locking. Normal Workspace writes
        // always take the Workspace turn before taking the Central turn.
        let workspace = self
            .owner_decision_workspace(request.body.entry_id())
            .await?;
        let workspace_turn = if let Some(workspace) = &workspace {
            Some(self.execution.workspace_turns().take(workspace).await)
        } else {
            None
        };
        let central_turn = self.execution.take_central_turn().await;
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        if request.target != *connection.organization()
            || !connection.client_type().allows_approval()
            || !connection.permits(FleetPermission::DecideApproval)
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        let Some(workspace) = workspace else {
            return committed_write_reply::<RecordOwnerDecisionRpc>(
                correlation,
                request.target,
                Ok(OwnerDecisionReply::NotFound {}),
            );
        };
        let (proposer, proposal) = self
            .read_owner_decision_proposal(request.body.entry_id())
            .await?
            .filter(|(_, proposal)| proposal.workspace_id == workspace)
            .ok_or_else(|| {
                fleet_runtime_ports::workspace_decode_error::corrupt(
                    "owner decision workspace routing",
                )
            })?;
        #[cfg(feature = "test-support")]
        let retained_entry = proposal.entry_id.clone();
        let result = self
            .apply_owner_decision_held(proposer, proposal, &request.body, connection.person())
            .await;
        drop(central_turn);
        drop(workspace_turn);
        if matches!(request.body, OwnerDecisionRequest::Record { .. }) {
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
                    let _ = self.after_event().await;
                    return Err(StoreFailure::AnswerLost);
                }
            }
            let _ = self.after_event().await;
        }
        committed_write_reply::<RecordOwnerDecisionRpc>(correlation, request.target, result)
    }
}
