#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Wire contract for bilateral workspace collaboration and shared-thread invitations
//! (`workspace-collaboration/DEL-01`, `R1`, `R2`, `D1`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_ids::SessionRef;
use workspace_ids::{PersonId, RequestId, ThreadId, WorkspaceCollaborationId, WorkspaceId};

mod answers;
mod values;
mod views;

pub use answers::{
    WorkspaceCollaborationAnswer, WorkspaceCollaborationRefusal, WorkspaceCollaborationResult,
};
pub use values::{
    CanonicalWorkspacePair, CanonicalWorkspacePairParts, CollaborationPageLimit, CollaborationSide,
    CollaborationWireValueError, DEFAULT_COLLABORATION_PAGE_LIMIT, MAX_COLLABORATION_PAGE_LIMIT,
    WorkspaceCollaborationState, WorkspacePairError,
};
pub use views::{
    CollaborationViewSeed, SharedThreadInvitationView, SharedThreadInvitationViewError,
    SharedThreadInvitationViewParts, WorkspaceCollaborationView, WorkspaceCollaborationViewError,
    WorkspaceCollaborationViewParts,
};

/// Authenticated caller presented at the workspace-collaboration governance boundary (`approvals/D37`).
/// Governance mutations require `Person`; `Session` remains representable so non-person attempts are refused explicitly.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CollaborationCaller {
    Person { person_id: PersonId },
    Session { session: SessionRef },
}

impl From<&crate::Caller> for CollaborationCaller {
    fn from(caller: &crate::Caller) -> Self {
        match caller {
            crate::Caller::Person { person_id, .. } => Self::Person {
                person_id: person_id.clone(),
            },
            crate::Caller::Session(session) => Self::Session {
                session: session.clone(),
            },
        }
    }
}

/// One bilateral workspace-collaboration command crossing into Central.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceCollaborationCommand {
    pub caller: CollaborationCaller,
    pub operation: WorkspaceCollaborationOperation,
}

/// Operations managing bilateral workspace collaborations and explicit shared-thread invitations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceCollaborationOperation {
    Propose {
        request_id: RequestId,
        proposing_workspace_id: WorkspaceId,
        peer_workspace_id: WorkspaceId,
    },
    Accept {
        request_id: RequestId,
        collaboration_id: WorkspaceCollaborationId,
        accepting_workspace_id: WorkspaceId,
    },
    Revoke {
        request_id: RequestId,
        collaboration_id: WorkspaceCollaborationId,
        revoking_workspace_id: WorkspaceId,
    },
    List {
        workspace_id: WorkspaceId,
        #[serde(default)]
        state: Option<WorkspaceCollaborationState>,
        #[serde(default)]
        limit: CollaborationPageLimit,
        #[serde(default)]
        after_collaboration_id: Option<WorkspaceCollaborationId>,
    },
    InviteWorkspaceToThread {
        request_id: RequestId,
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    },
    RevokeSharedThreadInvitation {
        request_id: RequestId,
        host_workspace_id: WorkspaceId,
        thread_id: ThreadId,
        invited_workspace_id: WorkspaceId,
    },
    ListSharedThreads {
        workspace_id: WorkspaceId,
        #[serde(default)]
        peer_workspace_id: Option<WorkspaceId>,
        #[serde(default)]
        limit: CollaborationPageLimit,
        #[serde(default)]
        after_thread_id: Option<ThreadId>,
    },
}

#[cfg(test)]
#[path = "workspace_collaboration_wire_test.rs"]
mod tests;
