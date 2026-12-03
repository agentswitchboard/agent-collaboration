#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Closed answers, typed refusals, and top-level outcomes for bilateral workspace collaboration.
use super::values::{CollaborationPageLimit, WorkspaceCollaborationState};
use super::views::{SharedThreadInvitationView, WorkspaceCollaborationView};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{RequestId, ThreadId, WorkspaceCollaborationId, WorkspaceId};

/// Every successful answer a bilateral workspace-collaboration operation can return.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceCollaborationAnswer {
    Proposed {
        request_id: RequestId,
        collaboration: Box<WorkspaceCollaborationView>,
    },
    Accepted {
        request_id: RequestId,
        collaboration: Box<WorkspaceCollaborationView>,
    },
    Revoked {
        request_id: RequestId,
        collaboration: Box<WorkspaceCollaborationView>,
    },
    Listed {
        limit: CollaborationPageLimit,
        after_collaboration_id: Option<WorkspaceCollaborationId>,
        collaborations: Vec<WorkspaceCollaborationView>,
        next_after_collaboration_id: Option<WorkspaceCollaborationId>,
    },
    SharedThreadInvited {
        request_id: RequestId,
        invitation: SharedThreadInvitationView,
    },
    SharedThreadInvitationRevoked {
        request_id: RequestId,
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    },
    SharedThreadsListed {
        limit: CollaborationPageLimit,
        after_thread_id: Option<ThreadId>,
        invitations: Vec<SharedThreadInvitationView>,
        next_after_thread_id: Option<ThreadId>,
    },
}

/// Every domain refusal for bilateral collaboration management and shared-thread invitations.
/// Empty variants use `{}` so unknown fields are strictly refused on decode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceCollaborationRefusal {
    PersonCallerRequired {},
    SameWorkspaceNotAllowed {
        workspace_id: WorkspaceId,
    },
    WorkspaceNotInPair {
        workspace_id: WorkspaceId,
    },
    ProposerCannotSelfApprove {
        proposing_workspace_id: WorkspaceId,
    },
    CollaborationAlreadyProposed {
        collaboration_id: WorkspaceCollaborationId,
    },
    CollaborationAlreadyActive {
        collaboration_id: WorkspaceCollaborationId,
    },
    CollaborationAlreadyRevoked {
        collaboration_id: WorkspaceCollaborationId,
    },
    CollaborationNotFound {
        collaboration_id: WorkspaceCollaborationId,
    },
    CollaborationNotActive {
        workspace_a_id: WorkspaceId,
        workspace_b_id: WorkspaceId,
        state: Option<WorkspaceCollaborationState>,
    },
    WorkspaceAuthorityDenied {
        workspace_id: WorkspaceId,
    },
    ThreadNotInHostWorkspace {
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
    },
    SharedThreadAlreadyInvited {
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    },
    SharedThreadInvitationNotFound {
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    },
    RequestIdReused {},
}

/// Top-level wire result for a bilateral workspace-collaboration command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceCollaborationResult {
    Done {
        answer: WorkspaceCollaborationAnswer,
    },
    Refused {
        refusal: WorkspaceCollaborationRefusal,
    },
    Conflict {},
    CentralUnavailable {},
    OutcomeUnknown {},
}
