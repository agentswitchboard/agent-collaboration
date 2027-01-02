//! Which person-link frames change organization state and so run in the
//! central turn. A read answers from its own reads of the stored floors and
//! rows, so it never waits behind an unrelated organization write.
use central_link_protocol::person_link_rpc::{WorkspaceJoinRequestOp, WorkspaceMembershipRequest};
use central_person_link::PersonFrame;
use fleet_signin::approval_person_commands::ApprovalPersonOperation;
use workspace_model::workspace_collaboration_wire::WorkspaceCollaborationOperation;

pub(super) fn person_frame_needs_central_turn(frame: &PersonFrame) -> bool {
    match frame {
        PersonFrame::Reply(_)
        | PersonFrame::ProtocolViolation { .. }
        | PersonFrame::ListMachines { .. }
        | PersonFrame::ListWorkspaces { .. }
        | PersonFrame::LookupWorkspace { .. }
        | PersonFrame::ListSessions { .. }
        | PersonFrame::ReadChangeRecords { .. } => false,
        PersonFrame::CreateWorkspace { .. }
        | PersonFrame::RevokeMachineEnrollment { .. }
        | PersonFrame::SetMachineWorkspaceAllowance { .. }
        | PersonFrame::AuthorizeSessionReattachment { .. }
        | PersonFrame::UpdateOrgWorkspaceSettings { .. } => true,
        PersonFrame::WorkspaceCollaboration { request, .. } => !matches!(
            request.body,
            WorkspaceCollaborationOperation::List { .. }
                | WorkspaceCollaborationOperation::ListSharedThreads { .. }
        ),
        PersonFrame::WorkspaceBot { request, .. } => request.body.mutation_request_id().is_some(),
        PersonFrame::WorkspaceMembership { request, .. } => {
            !matches!(request.body, WorkspaceMembershipRequest::ListMembers { .. })
        }
        PersonFrame::WorkspaceJoinRequest { request, .. } => !matches!(
            request.body,
            WorkspaceJoinRequestOp::ListMyJoinRequests { .. }
                | WorkspaceJoinRequestOp::ListWorkspaceJoinRequests { .. }
        ),
        PersonFrame::EngineRepair { request, .. } => !request.body.is_read(),
        PersonFrame::PersonSessionApproval { request, .. } => !request.body.is_read(),
        PersonFrame::Approval { operation, .. } => {
            // Listing can end expired grants and clear their outstanding countdowns.
            matches!(
                operation,
                ApprovalPersonOperation::Decide(_) | ApprovalPersonOperation::Lease(_)
            )
        }
        // Each is routed to its own handler, which chooses its own turns,
        // before the shared turn is considered.
        PersonFrame::OwnerDecision { .. }
        | PersonFrame::Automation { .. }
        | PersonFrame::DeleteWorkLogText { .. }
        | PersonFrame::SessionControl { .. }
        | PersonFrame::CreateSession { .. }
        | PersonFrame::OrganizationTicketSigningKeys { .. }
        | PersonFrame::IssueMachineCapabilityTicket { .. }
        | PersonFrame::SubscribeChanges { .. }
        | PersonFrame::SubscribeTicketAuthority(_)
        | PersonFrame::McpPerson { .. }
        | PersonFrame::Board { .. } => false,
    }
}
