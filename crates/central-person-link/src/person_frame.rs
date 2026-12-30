use crate::person_board_call::PersonBoardCall;
use central_link_protocol::{
    CorrelationId, LinkFrame,
    mcp_control_plane_rpc::McpPersonOp,
    owner_decision_rpc::OwnerDecisionRequest,
    person_link_rpc::{
        CreateOrganizationWorkspace, IssueMachineCapabilityTicket, ListOrganizationMachines,
        ListOrganizationWorkspaces, ListPersonSessions, LookupOrganizationWorkspace,
        OrganizationEngineRepairRequest, OrganizationTicketSigningKeysRequest,
        PersonSessionApprovalOp, ReadOrganizationChangeRecords,
        RevokeOrganizationMachineEnrollment, SetMachineWorkspaceAllowance,
        UpdateOrgWorkspaceSettings, WorkspaceJoinRequestOp, WorkspaceMembershipRequest,
    },
    session_create_rpc::CreateRemoteSessionRequest,
    ticket_authority_feed::SubscribeTicketAuthority,
};
use fleet_identity_protocol::{AuthorizeSessionReattachment, OrganizationId};
use fleet_rpc::Envelope;
use fleet_signin::approval_person_commands::ApprovalPersonOperation;

pub enum PersonAutomationCall {
    ListSchedules(central_link_protocol::person_link_rpc::PersonListSchedules),
    DisableSchedule(central_link_protocol::person_link_rpc::PersonScheduleChange),
    ManageSchedule(central_link_protocol::person_link_rpc::PersonScheduleManagement),
    EnableSchedule(central_link_protocol::person_link_rpc::PersonScheduleChange),
    ListRetiredWakes(central_link_protocol::person_link_rpc::PersonListRetiredWakes),
    RetryWakeDelivery(central_link_protocol::person_link_rpc::PersonWakeDeliveryChange),
    DiscardWakeDelivery(central_link_protocol::person_link_rpc::PersonWakeDeliveryChange),
}

impl PersonAutomationCall {
    #[must_use]
    pub fn is_write(&self) -> bool {
        match self {
            Self::ListSchedules(_) | Self::ListRetiredWakes(_) => false,
            Self::ManageSchedule(request) => request.operation().is_write(),
            Self::DisableSchedule(_)
            | Self::EnableSchedule(_)
            | Self::RetryWakeDelivery(_)
            | Self::DiscardWakeDelivery(_) => true,
        }
    }
}

pub enum PersonFrame {
    SubscribeChanges {
        topics: Vec<central_link_protocol::LiveTopic>,
    },
    Automation {
        correlation: CorrelationId,
        call: PersonAutomationCall,
    },
    DeleteWorkLogText {
        correlation: CorrelationId,
        request: Envelope<
            OrganizationId,
            central_link_protocol::person_link_rpc::PersonDeleteWorkLogText,
        >,
    },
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
    SessionControl {
        correlation: CorrelationId,
        request:
            Envelope<OrganizationId, central_link_protocol::person_link_rpc::PersonSessionTarget>,
        action: central_link_protocol::session_remote_ops_rpc::RemoteSessionAction,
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
