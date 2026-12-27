use crate::person_frame::PersonFrame;
use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, ReplyPayload,
    TypedCallResult, mcp_control_plane_rpc::McpPersonOp,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_signin::person_proof::PersonSocketAttachment;

/// Another organization is refused before any read; a client that may not
/// answer approvals cannot list, read, read arguments for, or decide MCP tool
/// approvals either.
pub(super) fn mcp_person(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, McpPersonOp>,
) -> PersonFrame {
    mcp_person_with_approval_gate(
        connection,
        correlation,
        request,
        connection.client_type().allows_approval(),
    )
}

pub(super) fn mcp_person_with_approval_gate(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, McpPersonOp>,
    allows_approval: bool,
) -> PersonFrame {
    if &request.target != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    let decides_approvals = match &request.body {
        McpPersonOp::ListMcpToolApprovals { .. }
        | McpPersonOp::ReadMcpToolApproval { .. }
        | McpPersonOp::ReadMcpToolArguments { .. }
        | McpPersonOp::DecideMcpToolApproval { .. } => true,
        McpPersonOp::RegisterConnector { .. }
        | McpPersonOp::UpdateConnectorTools { .. }
        | McpPersonOp::ListConnectors { .. }
        | McpPersonOp::StartAccountConnect { .. }
        | McpPersonOp::DisconnectAccount { .. }
        | McpPersonOp::ListAccounts {}
        | McpPersonOp::AttachConnector { .. }
        | McpPersonOp::BindPersonalAccount { .. }
        | McpPersonOp::SetAttachmentCeiling { .. }
        | McpPersonOp::SetOwnerPersonalDefault { .. }
        | McpPersonOp::SetAttachmentState { .. }
        | McpPersonOp::SetSubjectGrant { .. }
        | McpPersonOp::PreviewPolicyChange { .. }
        | McpPersonOp::ConfirmPolicyProposal { .. }
        | McpPersonOp::ReadWorkspaceMcp { .. } => false,
    };
    if decides_approvals && !allows_approval {
        return refusal(correlation, LinkCallRefusal::NotPermitted);
    }
    PersonFrame::McpPerson {
        correlation,
        request,
    }
}

pub(super) fn gateway_permits(connection: &PersonSocketAttachment, request: &CentralCall) -> bool {
    let Some(pin) = connection.target_machine_id() else {
        return false;
    };
    match request {
        CentralCall::IssueMachineCapabilityTicket(req) => &req.body.machine_id == pin,
        CentralCall::CreateSession(req) => &req.body.target_machine_id == pin,
        // These calls carry no machine selector. person_session_reads and
        // ApprovalWorkspaceScope apply the socket pin before pagination or lookup.
        CentralCall::ListPersonSessions(_)
        | CentralCall::ListPersonApprovals(_)
        | CentralCall::ReadPersonApproval(_)
        | CentralCall::DecidePersonApproval(_) => true,
        _ => false,
    }
}

pub(super) fn refuse_request(request: &central_link_protocol::LinkRequest) -> LinkFrame {
    LinkFrame::Data(DataFrame::Reply {
        correlation_id: request.correlation_id().clone(),
        result: Box::new(ReplyPayload::workspace_refused(
            request.payload(),
            workspace_model::RefusalReason::WorkspaceNotAllowed,
        )),
    })
}

pub(super) fn refusal(correlation_id: CorrelationId, reason: LinkCallRefusal) -> PersonFrame {
    reply(DataFrame::CentralCallReply {
        correlation_id,
        result: Box::new(TypedCallResult::Refused { reason }),
    })
}

pub(super) fn reply(frame: DataFrame) -> PersonFrame {
    PersonFrame::Reply(vec![LinkFrame::Data(frame)])
}
