//! The authority and two-state lifetime of one admitted person connection.
#![forbid(unsafe_code)]

mod board_dispatch;
use board_dispatch::board;
mod connection_registry;
mod gateway_policy;
pub use connection_registry::{PersonConnectionRegistry, RegisteredPersonConnection};
use gateway_policy::{gateway_permits, refusal, refuse_request, reply};

use fleet_identity_protocol::{AuthorizeSessionReattachment, OrganizationId};
use fleet_signin::FleetPermission;
pub use fleet_signin::person_proof::{PersonClientType, PersonSocketAttachment};
mod connection_lifetime;
pub use connection_lifetime::{PersonConnectionState, PersonRevision};

use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    ProtocolError, RequestRefusal, RequestStatusAnswer, TokenRenewalRefusal, TokenRenewalResult,
    decode_text,
    mcp_control_plane_rpc::McpPersonOp,
    owner_decision_rpc::OwnerDecisionRequest,
    person_link_rpc::{
        CreateOrganizationWorkspace, FetchPersonInbox, IssueMachineCapabilityTicket,
        ListMachineHarnessSnapshots, ListOrganizationMachines, ListOrganizationWorkspaces,
        ListPersonSessions, ListThreadPosts, ListWorkspaceThreads, LookupOrganizationWorkspace,
        MachineOnboardingOp, OrganizationEngineRepairRequest, OrganizationTicketSigningKeysRequest,
        PersonSessionApprovalOp, PostToThread, ReadOrganizationChangeRecords,
        ReadWorkspaceHarnessUsage, RevokeOrganizationMachineEnrollment, SendPersonDirectNudge,
        SetMachineProfilePolicy, SetMachineWorkspaceAllowance, UpdateOrgWorkspaceSettings,
        WorkspaceExtensionsOp, WorkspaceJoinRequestOp, WorkspaceMembershipRequest,
    },
    session_create_rpc::CreateRemoteSessionRequest,
    ticket_authority_feed::{
        SubscribeTicketAuthority, TicketAuthorityRefusal, TicketAuthorityRefused,
    },
};
use fleet_rpc::Envelope;
use fleet_signin::approval_person_commands::{
    ApprovalDecideRequest, ApprovalListRequest, ApprovalPersonOperation, ApprovalReadRequest,
};

pub enum PersonFrame {
    Reply(Vec<LinkFrame>),
    ListWorkspaces {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ListOrganizationWorkspaces>,
    },
    CreateWorkspace {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, CreateOrganizationWorkspace>,
    },
    LookupWorkspace {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, LookupOrganizationWorkspace>,
    },
    ReadChangeRecords {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ReadOrganizationChangeRecords>,
    },
    EngineRepair {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, OrganizationEngineRepairRequest>,
    },
    RevokeMachineEnrollment {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, RevokeOrganizationMachineEnrollment>,
    },
    ListMachineHarnessSnapshots {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ListMachineHarnessSnapshots>,
    },
    SetMachineProfilePolicy {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, SetMachineProfilePolicy>,
    },
    MachineOnboarding {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, MachineOnboardingOp>,
    },
    ReadWorkspaceHarnessUsage {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ReadWorkspaceHarnessUsage>,
    },
    WorkspaceExtensions {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, WorkspaceExtensionsOp>,
    },
    ListMachines {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ListOrganizationMachines>,
    },
    SetMachineWorkspaceAllowance {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, SetMachineWorkspaceAllowance>,
    },
    WorkspaceCollaboration {
        correlation: CorrelationId,
        request: Envelope<
            OrganizationId,
            workspace_model::workspace_collaboration_wire::WorkspaceCollaborationOperation,
        >,
    },
    WorkspaceBot {
        correlation: CorrelationId,
        request:
            Envelope<OrganizationId, workspace_model::workspace_bot_wire::WorkspaceBotOperation>,
    },
    WorkspaceMembership {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, WorkspaceMembershipRequest>,
    },
    WorkspaceJoinRequest {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, WorkspaceJoinRequestOp>,
    },
    UpdateOrgWorkspaceSettings {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, UpdateOrgWorkspaceSettings>,
    },
    PersonSessionApproval {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, PersonSessionApprovalOp>,
    },
    ListSessions {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, ListPersonSessions>,
    },
    /// One Board or nudge call; the workspace's permission is decided with
    /// the floors, so a non-member gets a typed refusal.
    Board {
        correlation: CorrelationId,
        call: PersonBoardCall,
    },
    Approval {
        correlation: CorrelationId,
        operation: ApprovalPersonOperation,
    },
    OwnerDecision {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, OwnerDecisionRequest>,
    },
    CreateSession {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, CreateRemoteSessionRequest>,
    },
    AuthorizeSessionReattachment {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, AuthorizeSessionReattachment>,
    },
    /// The person asks for a workspace-capability ticket for one machine (`sessions/DEL-23`).
    OrganizationTicketSigningKeys {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, OrganizationTicketSigningKeysRequest>,
    },
    IssueMachineCapabilityTicket {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, IssueMachineCapabilityTicket>,
    },
    /// The person's daemon opens a ticket authority sync session for one target machine.
    SubscribeTicketAuthority(SubscribeTicketAuthority),
    /// One MCP control-plane call (`switchboard-mcp-portal` DEL-MP-1a): catalog,
    /// connect, attach, grants, proposals, or a one-call tool approval. Who may
    /// do it, F-35 included, is decided with the floors.
    McpPerson {
        correlation: CorrelationId,
        request: Envelope<OrganizationId, McpPersonOp>,
    },
    /// A frame central will not serve; the socket closes with `reason`.
    ProtocolViolation {
        reason: &'static str,
    },
}

/// The Board reads and writes and the private nudge a person may send over
/// their link, each addressed to the connection's own organization.
pub enum PersonBoardCall {
    ListWorkspaceThreads(Envelope<OrganizationId, ListWorkspaceThreads>),
    ListThreadPosts(Envelope<OrganizationId, ListThreadPosts>),
    PostToThread(Envelope<OrganizationId, PostToThread>),
    FetchPersonInbox(Envelope<OrganizationId, FetchPersonInbox>),
    SendPersonDirectNudge(Envelope<OrganizationId, SendPersonDirectNudge>),
}

impl PersonBoardCall {
    #[must_use]
    pub fn target(&self) -> &OrganizationId {
        match self {
            Self::ListWorkspaceThreads(request) => &request.target,
            Self::ListThreadPosts(request) => &request.target,
            Self::PostToThread(request) => &request.target,
            Self::FetchPersonInbox(request) => &request.target,
            Self::SendPersonDirectNudge(request) => &request.target,
        }
    }
}

/// Another organization is refused before any read; a client that may not
/// answer approvals cannot list, read or decide MCP tool approvals either.
fn mcp_person(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    request: Envelope<OrganizationId, McpPersonOp>,
) -> PersonFrame {
    if &request.target != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    let decides_approvals = match &request.body {
        McpPersonOp::ListMcpToolApprovals { .. }
        | McpPersonOp::ReadMcpToolApproval { .. }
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
    if decides_approvals && !connection.client_type().allows_approval() {
        return refusal(correlation, LinkCallRefusal::NotPermitted);
    }
    PersonFrame::McpPerson {
        correlation,
        request,
    }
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
            CentralCall::ListMachineHarnessSnapshots(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::ListMachineHarnessSnapshots {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::SetMachineProfilePolicy(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::SetMachineProfilePolicy {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::MachineOnboarding(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::MachineOnboarding {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::ReadWorkspaceHarnessUsage(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::ReadWorkspaceHarnessUsage {
                    correlation: correlation_id,
                    request,
                }
            }
            CentralCall::WorkspaceExtensions(request)
                if &request.target == connection.organization() =>
            {
                PersonFrame::WorkspaceExtensions {
                    correlation: correlation_id,
                    request,
                }
            }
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
            | CentralCall::ListMachineHarnessSnapshots(_)
            | CentralCall::SetMachineProfilePolicy(_)
            | CentralCall::MachineOnboarding(_)
            | CentralCall::ReadWorkspaceHarnessUsage(_)
            | CentralCall::WorkspaceExtensions(_)
            | CentralCall::RegisterMachineHandoffKey(_)
            | CentralCall::PublishMachineHarnessSnapshot(_)
            | CentralCall::ReportMachineOnboardingChallenge(_)
            | CentralCall::SettleMachineOnboardingCeremony(_)
            | CentralCall::ReportWorkspaceExtensionProjection(_)
            | CentralCall::WorkspaceCollaboration(_)
            | CentralCall::WorkspaceBot(_)
            | CentralCall::WorkspaceMembership(_)
            | CentralCall::WorkspaceJoinRequest(_)
            | CentralCall::UpdateOrgWorkspaceSettings(_)
            | CentralCall::PersonSessionApproval(_)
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
            | CentralCall::ListClosedMachineSessions(_)
            | CentralCall::EndFleetSession(_)
            | CentralCall::EndedSessionsSince(_)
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
            | DataFrame::RevocationSyncReady(_),
        ) => PersonFrame::ProtocolViolation {
            reason: UNSUPPORTED_PERSON_FRAME,
        },
    }
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_tests;
