//! Read organization data over an admitted person link.

mod change_records;
#[cfg(test)]
mod closed_wire_test_support;
mod engine_repair;
mod machine_management;
mod machine_revocation;
mod machine_ticket_issuance;
mod org_workspace_settings;
#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
#[path = "person_link_rpc/person_approvals_typescript_test.rs"]
mod person_approvals_typescript_tests;
#[cfg(test)]
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
mod person_link_wire_export_test;
mod person_session_list;
pub(crate) mod person_wire_codec;
mod session_approvals;
mod ticket_signing_keys;
pub use ticket_signing_keys::{
    KeyCustodyUnavailableReason, OrganizationTicketSigningKeysRefusal,
    OrganizationTicketSigningKeysReply, OrganizationTicketSigningKeysRequest,
    OrganizationTicketSigningKeysRpc, TicketSigningKeyId, TicketSigningKeyLifecycleWire,
    TicketSigningKeySummary,
};
#[cfg(test)]
#[path = "person_link_rpc_test.rs"]
mod tests;
mod workspace_boards_nudge;
mod workspace_content;
pub use workspace_content::{WorkspaceBotRpc, WorkspaceCollaborationRpc};
mod workspace_directory_list;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "person_link_rpc/workspace_governance_typescript_compile_test.rs"]
mod workspace_governance_typescript_compile_tests;
#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
#[path = "person_link_rpc/workspace_governance_typescript_test.rs"]
mod workspace_governance_typescript_tests;
mod workspace_join_requests;
mod workspace_membership;
pub use change_records::{
    AuditChangeKind, AuditChangeOrigin, AuditRecord, ChangeRecordPageLimit, MachineAllowanceState,
    ReadOrganizationChangeRecords, ReadOrganizationChangeRecordsResult,
    ReadOrganizationChangeRecordsRpc, TargetedAuditRecord,
};
pub use engine_repair::{
    EngineRepairFailureClass, EngineRepairKind, EngineRepairKindHealth, EngineRepairRetiredItem,
    EngineRepairRpc, InvalidPersonEngineRetiredPageLimit, OrganizationEngineRepairRefusal,
    OrganizationEngineRepairReply, OrganizationEngineRepairRequest, PersonEngineRetiredPageLimit,
};
pub use machine_management::{
    InvalidPersonMachinePageLimit, ListOrganizationMachines, ListOrganizationMachinesRpc,
    MACHINE_PAGE_BODY_BUDGET_BYTES, MAX_ACTIVE_ALLOWANCES_PER_MACHINE, MachinePageBudgetError,
    OrganizationMachine, OrganizationMachinePage, OrganizationMachinePresence,
    OrganizationMachineState, OrganizationMachineStateFilter,
    OrganizationMachineWorkspaceAllowance, PERSON_MACHINE_PAGE_LIMIT, PersonMachinePageLimit,
    SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceRefusal,
    SetMachineWorkspaceAllowanceResult, SetMachineWorkspaceAllowanceRpc,
};
pub use machine_revocation::{
    RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentRefusal,
    RevokeOrganizationMachineEnrollmentResult, RevokeOrganizationMachineEnrollmentRpc,
};
pub use machine_ticket_issuance::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketRefusal,
    IssueMachineCapabilityTicketResult, IssueMachineCapabilityTicketRpc,
    IssuedMachineCapabilityTicket, MAX_WORKSPACES_PER_TICKET,
};
pub use org_workspace_settings::{
    FieldPatch, OrgWorkspaceTargetState, UpdateOrgWorkspaceSettings,
    UpdateOrgWorkspaceSettingsRefusal, UpdateOrgWorkspaceSettingsReply,
    UpdateOrgWorkspaceSettingsRpc,
};
pub use person_session_list::{
    InvalidPersonSessionPageLimit, ListPersonSessions, ListPersonSessionsRpc,
    PERSON_SESSION_PAGE_LIMIT, PersonSessionCursor, PersonSessionPage,
    PersonSessionPageBudgetError, PersonSessionPageLimit, PersonSessionState, PersonSessionSummary,
};
pub use session_approvals::{
    FULL_ACCESS_TARGET_TEXT_MAX_BYTES, FullAccessTargetText, InvalidFullAccessTargetText,
    PersonSessionApprovalOp, PersonSessionApprovalRefusal, PersonSessionApprovalReply,
    PersonSessionApprovalRpc, SessionActionApprovalRecord, SessionApprovalCursor,
    SessionApprovalKind, SessionApprovalOutcomeError, SessionApprovalSubject,
    SessionFullAccessTarget,
};
pub use workspace_boards_nudge::{
    BoardPostOrder, BoardThreadCursor, FetchPersonInbox, FetchPersonInboxRpc,
    InvalidPersonBoardPageLimit, ListThreadPosts, ListThreadPostsRpc, ListWorkspaceThreads,
    ListWorkspaceThreadsRpc, PERSON_BOARD_PAGE_LIMIT, PersonBoardIdentity, PersonBoardPageLimit,
    PersonBoardPost, PersonBoardPostPage, PersonBoardRefusalReason, PersonBoardThreadPage,
    PersonBoardThreadState, PersonBoardThreadSummary, PersonDirectNudgeRefusalReason,
    PersonDirectNudgeReply, PersonInboxItem, PersonInboxPage, PersonPostToThreadReply,
    PersonSeatedActor, PersonSessionLiveness, PostToThread, PostToThreadRpc, SendPersonDirectNudge,
    SendPersonDirectNudgeRpc,
};
pub use workspace_directory_list::{
    CallerWorkspaceMembership, OrganizationWorkspaceListEntry, OrganizationWorkspacePage,
};
pub use workspace_join_requests::{
    JoinRequestDecision, MyJoinRequestCursor, MyJoinRequestRecord, WorkspaceJoinRequestCursor,
    WorkspaceJoinRequestOp, WorkspaceJoinRequestRecord, WorkspaceJoinRequestRefusal,
    WorkspaceJoinRequestReply, WorkspaceJoinRequestRpc,
};
pub use workspace_membership::{
    MembershipCursor, WorkspaceMemberRecord, WorkspaceMembershipRefusal, WorkspaceMembershipReply,
    WorkspaceMembershipRequest, WorkspaceMembershipRpc,
};

use approval_request_protocol::ApprovalRequestId;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use workspace_ids::{CentralSessionId, RequestId, WorkspaceId};
use workspace_model::Description;
/// The approval states, resolutions and notes the session approval and join
/// request records carry, so a reader of those records needs only this crate.
pub use workspace_model::workspace_membership::{
    JoinNote, JoinRequestResolution, JoinRequestState,
};
pub use workspace_model::{PostText, ResourceName};

pub const PERSON_WORKSPACE_PAGE_LIMIT: u16 = 100;

pub struct ListOrganizationWorkspacesRpc;

impl IndependentReplyRpc for ListOrganizationWorkspacesRpc {}

impl Rpc for ListOrganizationWorkspacesRpc {
    type Target = OrganizationId;
    type Request = ListOrganizationWorkspaces;
    type Reply = OrganizationWorkspacePage;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ListOrganizationWorkspaces {
    pub operation_id: RequestId,
    pub after: Option<WorkspaceId>,
    pub limit: PersonWorkspacePageLimit,
}

impl<'de> Deserialize<'de> for ListOrganizationWorkspaces {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            operation_id: RequestId,
            after: Option<WorkspaceId>,
            limit: PersonWorkspacePageLimit,
        }
        let Fields {
            operation_id,
            after,
            limit,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            operation_id,
            after,
            limit,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PersonWorkspacePageLimit(
    #[schemars(range(min = 1, max = PERSON_WORKSPACE_PAGE_LIMIT))] u16,
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("workspace page limit is outside 1..=100")]
pub struct InvalidPersonWorkspacePageLimit;

impl TryFrom<u16> for PersonWorkspacePageLimit {
    type Error = InvalidPersonWorkspacePageLimit;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=PERSON_WORKSPACE_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonWorkspacePageLimit)
    }
}

impl From<PersonWorkspacePageLimit> for u16 {
    fn from(limit: PersonWorkspacePageLimit) -> Self {
        limit.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OrganizationWorkspace {
    pub workspace_id: WorkspaceId,
    pub name: ResourceName,
    pub description: Description,
    pub state: OrganizationWorkspaceState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationWorkspaceState {
    Active,
    Archiving,
    Archived,
}

pub struct CreateOrganizationWorkspaceRpc;

impl IndependentReplyRpc for CreateOrganizationWorkspaceRpc {}

impl Rpc for CreateOrganizationWorkspaceRpc {
    type Target = OrganizationId;
    type Request = CreateOrganizationWorkspace;
    type Reply = CreateOrganizationWorkspaceResult;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct CreateOrganizationWorkspace {
    pub operation_id: RequestId,
    pub name: WorkspaceCreateName,
    pub description: WorkspaceCreateDescription,
}

impl<'de> Deserialize<'de> for CreateOrganizationWorkspace {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            operation_id: RequestId,
            name: WorkspaceCreateName,
            description: WorkspaceCreateDescription,
        }
        let Fields {
            operation_id,
            name,
            description,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            operation_id,
            name,
            description,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct WorkspaceCreateName(ResourceName);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("workspace name must be trimmed and contain 1 to 256 UTF-8 bytes")]
pub struct InvalidWorkspaceCreateName;

impl TryFrom<String> for WorkspaceCreateName {
    type Error = InvalidWorkspaceCreateName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim() != value {
            return Err(InvalidWorkspaceCreateName);
        }
        ResourceName::try_from(value)
            .map(Self)
            .map_err(|_| InvalidWorkspaceCreateName)
    }
}
impl From<WorkspaceCreateName> for String {
    fn from(name: WorkspaceCreateName) -> Self {
        name.0.into()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct WorkspaceCreateDescription(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("workspace description exceeds 2048 UTF-8 bytes")]
pub struct InvalidWorkspaceCreateDescription;

impl TryFrom<String> for WorkspaceCreateDescription {
    type Error = InvalidWorkspaceCreateDescription;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        (value.len() <= 2048)
            .then_some(Self(value))
            .ok_or(InvalidWorkspaceCreateDescription)
    }
}
impl From<WorkspaceCreateDescription> for String {
    fn from(description: WorkspaceCreateDescription) -> Self {
        description.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum CreateOrganizationWorkspaceResult {
    Created {
        workspace: OrganizationWorkspace,
    },
    Refused {
        reason: CreateOrganizationWorkspaceRefusal,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum CreateOrganizationWorkspaceRefusal {
    NotPermitted {},
    SecondFactorRequired { within_seconds: NonZeroU32 },
    NameInUse {},
    Conflict {},
}

pub struct LookupOrganizationWorkspaceRpc;

impl IndependentReplyRpc for LookupOrganizationWorkspaceRpc {}

impl Rpc for LookupOrganizationWorkspaceRpc {
    type Target = OrganizationId;
    type Request = LookupOrganizationWorkspace;
    type Reply = LookupOrganizationWorkspaceResult;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct LookupOrganizationWorkspace {
    pub workspace_id: WorkspaceId,
}

impl<'de> Deserialize<'de> for LookupOrganizationWorkspace {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            workspace_id: WorkspaceId,
        }
        let Fields { workspace_id } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self { workspace_id })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum LookupOrganizationWorkspaceResult {
    Found { workspace: OrganizationWorkspace },
    Absent {},
    Refused { reason: OrganizationReadRefusal },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationReadRefusal {
    NotPermitted {},
}

pub const DEFAULT_PERSON_APPROVAL_PAGE_LIMIT: u16 = 50;
pub const MAX_PERSON_APPROVAL_PAGE_LIMIT: u16 = 100;
/// Leave room for the enclosing link frame and RPC envelope.
pub const APPROVAL_PAGE_BODY_BUDGET_BYTES: usize = crate::LINK_MAX_EGRESS_TEXT_BYTES - 4 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PersonApprovalPageLimit(
    #[schemars(range(min = 1, max = MAX_PERSON_APPROVAL_PAGE_LIMIT))] u16,
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("approval page limit is outside 1..=100")]
pub struct InvalidPersonApprovalPageLimit;

impl TryFrom<u16> for PersonApprovalPageLimit {
    type Error = InvalidPersonApprovalPageLimit;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=MAX_PERSON_APPROVAL_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonApprovalPageLimit)
    }
}

impl From<PersonApprovalPageLimit> for u16 {
    fn from(limit: PersonApprovalPageLimit) -> Self {
        limit.0
    }
}

impl Default for PersonApprovalPageLimit {
    fn default() -> Self {
        Self(DEFAULT_PERSON_APPROVAL_PAGE_LIMIT)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ListApprovalLeases {
    pub workspace_id: Option<WorkspaceId>,
    pub include_ended: bool,
    pub cursor: Option<workspace_ids::ApprovalGrantLeaseId>,
    pub limit: PersonApprovalPageLimit,
}

impl<'de> Deserialize<'de> for ListApprovalLeases {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            workspace_id: Option<WorkspaceId>,
            include_ended: bool,
            cursor: Option<workspace_ids::ApprovalGrantLeaseId>,
            limit: PersonApprovalPageLimit,
        }
        let Fields {
            workspace_id,
            include_ended,
            cursor,
            limit,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            workspace_id,
            include_ended,
            cursor,
            limit,
        })
    }
}

pub struct GrantApprovalLeaseRpc;

impl IndependentReplyRpc for GrantApprovalLeaseRpc {}

impl Rpc for GrantApprovalLeaseRpc {
    type Target = OrganizationId;
    type Request = approval_request_protocol::GrantApprovalLeaseRequest;
    type Reply = approval_request_protocol::GrantApprovalLeaseReply;
}

pub struct RevokeApprovalLeaseRpc;

impl IndependentReplyRpc for RevokeApprovalLeaseRpc {}

impl Rpc for RevokeApprovalLeaseRpc {
    type Target = OrganizationId;
    type Request = approval_request_protocol::RevokeApprovalLeaseRequest;
    type Reply = approval_request_protocol::RevokeApprovalLeaseReply;
}

pub struct ListApprovalLeasesRpc;

impl IndependentReplyRpc for ListApprovalLeasesRpc {}

impl Rpc for ListApprovalLeasesRpc {
    type Target = OrganizationId;
    type Request = ListApprovalLeases;
    type Reply = approval_request_protocol::ListApprovalLeasesReply;
}

pub struct ListPersonApprovalsRpc;

impl IndependentReplyRpc for ListPersonApprovalsRpc {}

impl Rpc for ListPersonApprovalsRpc {
    type Target = OrganizationId;
    type Request = ListPersonApprovals;
    type Reply = approval_request_protocol::ApprovalListReply;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ListPersonApprovals {
    pub filter: approval_request_protocol::ApprovalListFilter,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ApprovalRequestId>,
    /// Lists only requests raised by this provider session; absent lists every session's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<CentralSessionId>,
    #[serde(default)]
    pub limit: PersonApprovalPageLimit,
}

pub struct ReadPersonApprovalRpc;

impl IndependentReplyRpc for ReadPersonApprovalRpc {}

impl Rpc for ReadPersonApprovalRpc {
    type Target = OrganizationId;
    type Request = ReadPersonApproval;
    type Reply = Box<approval_request_protocol::ApprovalReadReply>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ReadPersonApproval {
    pub request_id: ApprovalRequestId,
}

pub struct DecidePersonApprovalRpc;

impl IndependentReplyRpc for DecidePersonApprovalRpc {}

impl Rpc for DecidePersonApprovalRpc {
    type Target = OrganizationId;
    type Request = DecidePersonApproval;
    type Reply = approval_request_protocol::ApprovalDecideReply;
}

pub use workspace_model::workspace_bot_wire::{
    ApprovalOriginKind, BotApprovalProvenanceView, BotApprovalState, BotHarnessSubmission,
    BotInternalSessionState, BotInternalSessionView, WorkspaceBotAnswer, WorkspaceBotHarnessKind,
    WorkspaceBotOperation, WorkspaceBotRefusal, WorkspaceBotResult, WorkspaceBotState,
    WorkspaceBotView,
};
pub use workspace_model::workspace_collaboration_wire::{
    CollaborationPageLimit, SharedThreadCursor, SharedThreadInvitationView,
    WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationResult, WorkspaceCollaborationState, WorkspaceCollaborationView,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct DecidePersonApproval {
    pub request_id: ApprovalRequestId,
    pub operation_id: RequestId,
    pub answer: approval_request_protocol::Answer,
}

// The bodies use the same strict named-map decoding as the approval records.
impl<'de> Deserialize<'de> for ListPersonApprovals {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            filter: approval_request_protocol::ApprovalListFilter,
            cursor: Option<ApprovalRequestId>,
            session_id: Option<CentralSessionId>,
            #[serde(default)]
            limit: PersonApprovalPageLimit,
        }
        let fields: Fields = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            filter: fields.filter,
            cursor: fields.cursor,
            session_id: fields.session_id,
            limit: fields.limit,
        })
    }
}

impl<'de> Deserialize<'de> for ReadPersonApproval {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            request_id: ApprovalRequestId,
        }
        let Fields { request_id } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self { request_id })
    }
}

impl<'de> Deserialize<'de> for DecidePersonApproval {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            request_id: ApprovalRequestId,
            operation_id: RequestId,
            answer: approval_request_protocol::Answer,
        }
        let Fields {
            request_id,
            operation_id,
            answer,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            request_id,
            operation_id,
            answer,
        })
    }
}
