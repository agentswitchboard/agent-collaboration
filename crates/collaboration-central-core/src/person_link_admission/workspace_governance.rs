//! Person link frames for workspace membership, Ask-to-Join, org workspace
//! settings (`workspace-collaboration/DEL-04`) and Mac owners' session
//! approvals (`initiative/D119`, P1). Authority is decided in
//! Central's governance calls, so the person gets typed refusals; this layer
//! only frames the answers. A write whose commit may have happened answers
//! nothing, so the person retries with the same operation.
use super::PersonLinkReply;
use super::replies::{committed_write_reply, organization_read_reply};
use crate::governance_list_turn::ListTurn;
use crate::{GovernanceCaller, WorkspaceRuntime};
use central_link_protocol::person_link_rpc::{
    PersonSessionApprovalRpc, UpdateOrgWorkspaceSettingsRpc, WorkspaceJoinRequestOp,
    WorkspaceJoinRequestRpc, WorkspaceMembershipRequest, WorkspaceMembershipRpc,
};
use central_person_link::{PersonFrame, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_runtime::TurnGuard;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::person_proof::{OrganizationFloor, PersonFloor};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_workspace_governance(
        &self,
        completed: &mut crate::person_event::PersonEvent,
        connection: &PersonSocketAttachment,
        turn: Option<TurnGuard<'_>>,
        frame: PersonFrame,
        organization: OrganizationFloor,
        person: PersonFloor,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        let caller = GovernanceCaller::from_person_link(
            connection,
            now.timestamp_millis(),
            organization,
            person,
        );
        // A list without the turn takes it only to expire a due row.
        let list_turn = match turn {
            Some(_) => ListTurn::Held,
            None => ListTurn::NotHeld,
        };
        let reply = match frame {
            PersonFrame::WorkspaceMembership {
                correlation,
                request,
            } => {
                let is_read =
                    matches!(request.body, WorkspaceMembershipRequest::ListMembers { .. });
                let answer = self
                    .execute_workspace_membership_held(&caller, request.body, now)
                    .await
                    .map(Box::new);
                drop(turn);
                completed.committed = true;
                if is_read {
                    organization_read_reply::<WorkspaceMembershipRpc>(
                        correlation,
                        request.target,
                        answer,
                    )
                } else {
                    committed_write_reply::<WorkspaceMembershipRpc>(
                        correlation,
                        request.target,
                        answer,
                    )?
                }
            }
            PersonFrame::WorkspaceJoinRequest {
                correlation,
                request,
            } => {
                let is_read = matches!(
                    request.body,
                    WorkspaceJoinRequestOp::ListMyJoinRequests { .. }
                        | WorkspaceJoinRequestOp::ListWorkspaceJoinRequests { .. }
                );
                let answer = self
                    .execute_workspace_join_request_held(&caller, request.body, now, list_turn)
                    .await
                    .map(Box::new);
                drop(turn);
                completed.committed = true;
                if is_read {
                    organization_read_reply::<WorkspaceJoinRequestRpc>(
                        correlation,
                        request.target,
                        answer,
                    )
                } else {
                    committed_write_reply::<WorkspaceJoinRequestRpc>(
                        correlation,
                        request.target,
                        answer,
                    )?
                }
            }
            PersonFrame::PersonSessionApproval {
                correlation,
                request,
            } => {
                let is_read = request.body.is_read();
                let answer = self
                    .execute_person_session_approval_held(&caller, request.body, now, list_turn)
                    .await
                    .map(Box::new);
                drop(turn);
                completed.committed = true;
                if is_read {
                    organization_read_reply::<PersonSessionApprovalRpc>(
                        correlation,
                        request.target,
                        answer,
                    )
                } else {
                    committed_write_reply::<PersonSessionApprovalRpc>(
                        correlation,
                        request.target,
                        answer,
                    )?
                }
            }
            PersonFrame::UpdateOrgWorkspaceSettings {
                correlation,
                request,
            } => {
                let answer = self
                    .execute_org_workspace_settings_held(&caller, request.body, now)
                    .await;
                drop(turn);
                completed.committed = true;
                committed_write_reply::<UpdateOrgWorkspaceSettingsRpc>(
                    correlation,
                    request.target,
                    answer,
                )?
            }
            PersonFrame::Reply(_)
            | PersonFrame::ListWorkspaces { .. }
            | PersonFrame::CreateWorkspace { .. }
            | PersonFrame::LookupWorkspace { .. }
            | PersonFrame::ReadChangeRecords { .. }
            | PersonFrame::EngineRepair { .. }
            | PersonFrame::RevokeMachineEnrollment { .. }
            | PersonFrame::ListMachines { .. }
            | PersonFrame::ListMachineHarnessSnapshots { .. }
            | PersonFrame::SetMachineProfilePolicy { .. }
            | PersonFrame::MachineOnboarding { .. }
            | PersonFrame::ReadWorkspaceHarnessUsage { .. }
            | PersonFrame::WorkspaceExtensions { .. }
            | PersonFrame::SetMachineWorkspaceAllowance { .. }
            | PersonFrame::WorkspaceCollaboration { .. }
            | PersonFrame::WorkspaceBot { .. }
            | PersonFrame::Approval { .. }
            | PersonFrame::OwnerDecision { .. }
            | PersonFrame::CreateSession { .. }
            | PersonFrame::AuthorizeSessionReattachment { .. }
            | PersonFrame::ListSessions { .. }
            | PersonFrame::OrganizationTicketSigningKeys { .. }
            | PersonFrame::IssueMachineCapabilityTicket { .. }
            | PersonFrame::SubscribeTicketAuthority(_)
            | PersonFrame::Board { .. }
            | PersonFrame::McpPerson { .. }
            | PersonFrame::ProtocolViolation { .. } => PersonLinkReply::ProtocolViolation {
                reason: central_person_link::UNSUPPORTED_PERSON_FRAME,
            },
        };
        Ok(reply)
    }
}
