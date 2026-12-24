use super::{PersonFrame, PersonSocketAttachment};
use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame, ReplyPayload,
    TypedCallResult,
};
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
