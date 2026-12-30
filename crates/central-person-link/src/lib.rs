//! The authority and two-state lifetime of one admitted person connection.
#![forbid(unsafe_code)]

mod board_dispatch;
use board_dispatch::board;
mod connection_registry;
mod gateway_policy;
mod person_board_call;
mod person_frame;
pub use connection_registry::{PersonConnectionRegistry, RegisteredPersonConnection};
use gateway_policy::{gateway_permits, mcp_person, refusal, refuse_request, reply};
pub use person_board_call::PersonBoardCall;
pub use person_frame::{PersonAutomationCall, PersonFrame};

use fleet_signin::FleetPermission;
pub use fleet_signin::person_proof::{PersonClientType, PersonSocketAttachment};
mod connection_lifetime;
pub use connection_lifetime::{PersonConnectionState, PersonRevision};

use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame, LiveTopic,
    LiveTopicSet, ProtocolError, RequestRefusal, RequestStatusAnswer, TokenRenewalRefusal,
    TokenRenewalResult, decode_text,
    mcp_control_plane_rpc::McpPersonOp,
    ticket_authority_feed::{TicketAuthorityRefusal, TicketAuthorityRefused},
};
use fleet_rpc::Envelope;
use fleet_signin::approval_person_commands::{
    ApprovalDecideRequest, ApprovalListRequest, ApprovalPersonOperation, ApprovalReadRequest,
};

pub fn granted_live_topics(
    connection: &PersonSocketAttachment,
    topics: Vec<LiveTopic>,
) -> LiveTopicSet {
    topics
        .into_iter()
        .filter(|topic| {
            connection.client_type() == PersonClientType::Web
                && match topic {
                    LiveTopic::Approvals => connection.client_type().allows_approval(),
                    LiveTopic::Machines => connection.permits(FleetPermission::ViewOrganization),
                }
        })
        .collect()
}

fn approval(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    operation: ApprovalPersonOperation,
) -> PersonFrame {
    // The client-type policy for approvals, consulted on every approval frame.
    if !connection.client_type().allows_approval() {
        return refusal(correlation, LinkCallRefusal::NotPermitted);
    }
    if operation.organization() != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    PersonFrame::Approval {
        correlation,
        operation,
    }
}

/// The close reason for a frame central will not serve.
pub const UNSUPPORTED_PERSON_FRAME: &str = "unsupported person frame";
pub fn dispatch(connection: &PersonSocketAttachment, text: &str) -> PersonFrame {
    let frame = match decode_text(text, FrameDirection::ToCentral) {
        Ok(frame) => frame,
        Err(ProtocolError::UnknownTypedCall { correlation_id }) => {
            return refusal(correlation_id, LinkCallRefusal::UnknownCall);
        }
        Err(ProtocolError::Json(_)) => {
            return PersonFrame::ProtocolViolation {
                reason: if McpPersonOp::frame_omits_connect_grant(text) {
                    McpPersonOp::MISSING_CONNECT_GRANT
                } else {
                    UNSUPPORTED_PERSON_FRAME
                },
            };
        }
        Err(_) => {
            return PersonFrame::ProtocolViolation {
                reason: UNSUPPORTED_PERSON_FRAME,
            };
        }
    };
    if connection.client_type() == PersonClientType::TuiGateway {
        match &frame {
            LinkFrame::Data(DataFrame::CallCentral {
                correlation_id,
                request,
            }) if !gateway_permits(connection, request) => {
                if let CentralCall::EngineRepair(envelope) = request.as_ref() {
                    use central_link_protocol::{
                        CentralCallReply, TypedCallResult,
                        person_link_rpc::{
                            OrganizationEngineRepairRefusal, OrganizationEngineRepairReply,
                        },
                    };
                    return reply(DataFrame::CentralCallReply {
                        correlation_id: correlation_id.clone(),
                        result: Box::new(TypedCallResult::Answered {
                            reply: CentralCallReply::EngineRepair(Envelope {
                                target: envelope.target.clone(),
                                body: OrganizationEngineRepairReply::Refused {
                                    reason: OrganizationEngineRepairRefusal::NotPermitted {},
                                },
                            }),
                        }),
                    });
                }
                return refusal(correlation_id.clone(), LinkCallRefusal::NotPermitted);
            }
            LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) => {
                return reply(DataFrame::TicketAuthorityRefused(TicketAuthorityRefused {
                    sync_id: subscribe.sync_id.clone(),
                    reason: TicketAuthorityRefusal::NotPermitted {},
                }));
            }
            _ => {}
        }
    }
    match frame {
        LinkFrame::Ping => PersonFrame::Reply(vec![LinkFrame::Pong]),
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) => match *request {
            CentralCall::ListOrganizationWorkspaces(request)
                if &request.target == connection.organization()
                    && connection.permits(FleetPermission::ViewOrganization) =>
            {
                PersonFrame::ListWorkspaces {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::CreateOrganizationWorkspace(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::CreateWorkspace {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::LookupOrganizationWorkspace(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::LookupWorkspace {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::OrganizationTicketSigningKeys(_)
                if connection.client_type() != PersonClientType::Web =>
            {
                refusal(correlation_id, LinkCallRefusal::NotPermitted)
            }
            CentralCall::OrganizationTicketSigningKeys(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::OrganizationTicketSigningKeys {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::ReadOrganizationChangeRecords(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::ReadChangeRecords {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::EngineRepair(request) if &request.target == connection.organization() => {
                PersonFrame::EngineRepair {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::RevokeOrganizationMachineEnrollment(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::RevokeMachineEnrollment {
                    correlation: correlation_id,
                    request,
                }
            }
            // Like the workspace list: another organization, or a person who may
            // not view this one, is refused as a wrong target before any read.
            CentralCall::ListOrganizationMachines(request)
                if &request.target == connection.organization()
                    && connection.permits(FleetPermission::ViewOrganization) =>
            {
                PersonFrame::ListMachines {
                    correlation: correlation_id,
                    request,
                }
            }
            // Permission and second factor are decided with the floors, so the
            // person gets a typed refusal.
            CentralCall::SetMachineWorkspaceAllowance(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::SetMachineWorkspaceAllowance {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::WorkspaceCollaboration(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::WorkspaceCollaboration {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::WorkspaceBot(request) if &request.target == connection.organization() => {
                PersonFrame::WorkspaceBot {
                    correlation: correlation_id,
                    request,
                }
            }
            // Organization permission, second factor and workspace membership
            // are decided with the floors, so the person gets typed refusals.
            CentralCall::WorkspaceMembership(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::WorkspaceMembership {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::WorkspaceJoinRequest(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::WorkspaceJoinRequest {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::UpdateOrgWorkspaceSettings(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::UpdateOrgWorkspaceSettings {
                    correlation: correlation_id,
                    request,
                }
            }
            // Mac-owner standing, membership and second factor are decided
            // with the floors, so the person gets typed refusals.
            CentralCall::PersonSessionApproval(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::PersonSessionApproval {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::PersonListSchedules(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::ListSchedules(request.body),
                }
            }
            CentralCall::PersonDisableSchedule(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::DisableSchedule(request.body),
                }
            }
            CentralCall::PersonManageSchedule(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::ManageSchedule(request.body),
                }
            }
            CentralCall::PersonEnableSchedule(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::EnableSchedule(request.body),
                }
            }
            CentralCall::PersonListRetiredWakes(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::ListRetiredWakes(request.body),
                }
            }
            CentralCall::PersonRetryWakeDelivery(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::RetryWakeDelivery(request.body),
                }
            }
            CentralCall::PersonDiscardWakeDelivery(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::Automation {
                    correlation: correlation_id,
                    call: PersonAutomationCall::DiscardWakeDelivery(request.body),
                }
            }
            CentralCall::PersonDeleteWorkLogText(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::DeleteWorkLogText {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::PersonCloseSession(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::SessionControl {
                    correlation: correlation_id,
                    request,
                    action:
                        central_link_protocol::session_remote_ops_rpc::RemoteSessionAction::Close,
                }
            }
            CentralCall::PersonReopenSession(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::SessionControl {
                    correlation: correlation_id,
                    request,
                    action:
                        central_link_protocol::session_remote_ops_rpc::RemoteSessionAction::Reopen,
                }
            }
            // Which sessions the person may read is decided from their live
            // workspace memberships and machine allowances, so another
            // organization is the only refusal before the read.
            CentralCall::ListPersonSessions(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::ListSessions {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::ListWorkspaceThreads(request) => board(
                connection,
                correlation_id,
                PersonBoardCall::ListWorkspaceThreads(request),
            ),
            CentralCall::ListThreadPosts(request) => board(
                connection,
                correlation_id,
                PersonBoardCall::ListThreadPosts(request),
            ),
            CentralCall::PostToThread(request) => board(
                connection,
                correlation_id,
                PersonBoardCall::PostToThread(request),
            ),
            CentralCall::FetchPersonInbox(request) => board(
                connection,
                correlation_id,
                PersonBoardCall::FetchPersonInbox(request),
            ),
            CentralCall::SendPersonDirectNudge(request) => board(
                connection,
                correlation_id,
                PersonBoardCall::SendPersonDirectNudge(request),
            ),
            CentralCall::ListPersonApprovals(request) => approval(
                connection,
                correlation_id,
                ApprovalPersonOperation::List(ApprovalListRequest {
                    organization: request.target,
                    filter: request.body.filter,
                    cursor: request.body.cursor,
                    session_id: request.body.session_id,
                    limit: request.body.limit,
                }),
            ),
            CentralCall::ReadPersonApproval(request) => approval(
                connection,
                correlation_id,
                ApprovalPersonOperation::Read(ApprovalReadRequest {
                    organization: request.target,
                    request_id: request.body.request_id,
                }),
            ),
            CentralCall::DecidePersonApproval(request) => approval(
                connection,
                correlation_id,
                ApprovalPersonOperation::Decide(ApprovalDecideRequest {
                    organization: request.target,
                    request_id: request.body.request_id,
                    operation_id: request.body.operation_id,
                    answer: request.body.answer,
                }),
            ),
            CentralCall::RecordOwnerDecision(request)
                if &request.target == connection.organization()
                    && connection.client_type().allows_approval() =>
            {
                PersonFrame::OwnerDecision {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::RecordOwnerDecision(request) => refusal(
                correlation_id,
                if &request.target == connection.organization() {
                    LinkCallRefusal::NotPermitted
                } else {
                    LinkCallRefusal::WrongTarget
                },
            ),
            CentralCall::CreateSession(request)
                if &request.target == connection.organization()
                    && connection.client_type().allows_approval() =>
            {
                PersonFrame::CreateSession {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::CreateSession(request) => refusal(
                correlation_id,
                if &request.target == connection.organization() {
                    LinkCallRefusal::NotPermitted
                } else {
                    LinkCallRefusal::WrongTarget
                },
            ),
            CentralCall::AuthorizeSessionReattachment(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::AuthorizeSessionReattachment {
                    correlation: correlation_id,
                    request,
                }
            }
            // Which workspaces the ticket grants is decided from the person's live
            // memberships and the machine's allowances, so another organization is the only
            // refusal before the read.
            CentralCall::IssueMachineCapabilityTicket(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::IssueMachineCapabilityTicket {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::McpPerson(request) => mcp_person(connection, correlation_id, request),
            CentralCall::IssueMachineCapabilityTicket(_)
            | CentralCall::CreateOrganizationWorkspace(_)
            | CentralCall::ListOrganizationWorkspaces(_)
            | CentralCall::LookupOrganizationWorkspace(_)
            | CentralCall::OrganizationTicketSigningKeys(_)
            | CentralCall::ReadOrganizationChangeRecords(_)
            | CentralCall::RevokeOrganizationMachineEnrollment(_)
            | CentralCall::EngineRepair(_)
            | CentralCall::ListOrganizationMachines(_)
            | CentralCall::SetMachineWorkspaceAllowance(_)
            | CentralCall::WorkspaceCollaboration(_)
            | CentralCall::WorkspaceBot(_)
            | CentralCall::WorkspaceMembership(_)
            | CentralCall::WorkspaceJoinRequest(_)
            | CentralCall::UpdateOrgWorkspaceSettings(_)
            | CentralCall::PersonSessionApproval(_)
            | CentralCall::PersonListSchedules(_)
            | CentralCall::PersonDisableSchedule(_)
            | CentralCall::PersonManageSchedule(_)
            | CentralCall::PersonEnableSchedule(_)
            | CentralCall::PersonListRetiredWakes(_)
            | CentralCall::PersonRetryWakeDelivery(_)
            | CentralCall::PersonDiscardWakeDelivery(_)
            | CentralCall::PersonDeleteWorkLogText(_)
            | CentralCall::PersonCloseSession(_)
            | CentralCall::PersonReopenSession(_)
            | CentralCall::ListPersonSessions(_)
            | CentralCall::SessionActionApproval(_)
            | CentralCall::AuthorizeSessionReattachment(_)
            | CentralCall::RegisterRun(_)
            | CentralCall::Raise(_)
            | CentralCall::Stop(_)
            | CentralCall::ListApprovalsForSession(_)
            | CentralCall::ReadApprovalForSession(_)
            | CentralCall::DecideApprovalAsSession(_)
            | CentralCall::PassOnApproval(_)
            | CentralCall::CheckSessionStartEligibility(_)
            | CentralCall::ReadMachineWorkspaces(_)
            | CentralCall::RegisterFleetSession(_)
            | CentralCall::CloseSession(_)
            | CentralCall::ReopenSession(_)
            | CentralCall::ListWorkspaceSessions(_)
            | CentralCall::ControlRemoteSession(_)
            | CentralCall::ReadMachineSessionControlState(_)
            | CentralCall::StageRemotePromptPart(_)
            | CentralCall::PromptRemoteSession(_)
            | CentralCall::ReadRemotePromptPart(_)
            | CentralCall::ReportRemotePromptOutcome(_)
            | CentralCall::ListClosedMachineSessions(_)
            | CentralCall::EndFleetSession(_)
            | CentralCall::EndedSessionsSince(_)
            | CentralCall::PromoteEphemeralSession(_)
            | CentralCall::UpdateSessionTitle(_)
            | CentralCall::ReattachSession(_)
            | CentralCall::ReportMessageWaits(_)
            | CentralCall::MessageStatusDetail(_)
            | CentralCall::WakeCommand(_)
            | CentralCall::ScheduleCommand(_)
            | CentralCall::ReportScheduleRunOutcome(_)
            | CentralCall::WaitWakeFirstFire(_)
            | CentralCall::KeepWarmCommand(_) => {
                refusal(correlation_id, LinkCallRefusal::WrongTarget)
            }
        },
        LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) => {
            PersonFrame::SubscribeTicketAuthority(subscribe)
        }
        LinkFrame::Data(DataFrame::Request { request }) => {
            PersonFrame::Reply(vec![refuse_request(&request)])
        }
        LinkFrame::Data(DataFrame::Batch { requests }) => {
            PersonFrame::Reply(requests.requests().iter().map(refuse_request).collect())
        }
        LinkFrame::Data(DataFrame::RequestStatus { correlation_id, .. }) => {
            reply(DataFrame::RequestStatusReply {
                correlation_id,
                result: Box::new(RequestStatusAnswer::Refused(RequestRefusal::Workspace(
                    workspace_model::RefusalReason::WorkspaceNotAllowed,
                ))),
            })
        }
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id,
            receipts,
        }) => reply(DataFrame::ReceiptResults {
            correlation_id,
            results: vec![
                central_link_protocol::ReceiptResult::NotApplicable;
                receipts.receipts().len()
            ],
        }),
        LinkFrame::Data(DataFrame::RenewMachineToken { correlation_id, .. }) => {
            reply(DataFrame::MachineTokenRenewal {
                correlation_id,
                result: TokenRenewalResult::Refused {
                    reason: TokenRenewalRefusal::TokenRejected,
                },
            })
        }
        LinkFrame::Data(DataFrame::SubscribeChanges { topics })
            if connection.client_type() == PersonClientType::Web =>
        {
            PersonFrame::SubscribeChanges { topics }
        }
        LinkFrame::Pong
        | LinkFrame::Data(
            DataFrame::MacCallReply { .. }
            | DataFrame::MacCapabilities(_)
            | DataFrame::Welcome { .. }
            | DataFrame::Reply { .. }
            | DataFrame::RequestStatusReply { .. }
            | DataFrame::Deliver { .. }
            | DataFrame::ReceiptResults { .. }
            | DataFrame::CentralCallReply { .. }
            | DataFrame::CallMac { .. }
            | DataFrame::MachineTokenRenewal { .. }
            | DataFrame::TicketAuthorityRefused(_)
            | DataFrame::RevocationSyncChunk(_)
            | DataFrame::RevocationPush(_)
            | DataFrame::SubscribeChanges { .. }
            | DataFrame::ChangesSubscribed { .. }
            | DataFrame::CentralChanged { .. }
            | DataFrame::RevocationSyncReady(_),
        ) => PersonFrame::ProtocolViolation {
            reason: UNSUPPORTED_PERSON_FRAME,
        },
    }
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_tests;
