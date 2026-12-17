//! Local operator requests, selection outcomes and continuation state.
use crate::SessionApprovalSummary;
use serde::{Deserialize, Serialize};
use switchboard_message_system::WorkLinkEnrollment;
use workspace_ids::WorkspaceId;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceSource {
    Explicit,
    SingleAllowed,
    FolderDefault,
    MacDefault,
    Approval,
    ExistingAdmission,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedWorkspace {
    pub workspace_id: WorkspaceId,
    pub workspace_source: WorkspaceSource,
}

impl WorkspaceSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::SingleAllowed => "singleAllowed",
            Self::FolderDefault => "folderDefault",
            Self::MacDefault => "macDefault",
            Self::Approval => "approval",
            Self::ExistingAdmission => "existingAdmission",
        }
    }
}

/// Only this bounded instruction is legal in selection refusal details.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkspaceHint {
    #[serde(rename = "codex-router session default-workspace show")]
    Show,
}

pub const RETIRED_SESSIONS: &str = "the \"sessions\" section is retired: the Mac's default workspace lives in machine_local.sqlite; run \"codex-router session default-workspace set <workspace-id>\" and delete \"sessions\" from settings.jsonc";

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceSelectionError {
    #[error("NoAllowedWorkspace: the owner must first allow a workspace for this Mac")]
    NoAllowedWorkspace,
    #[error(
        "Ambiguous: This Mac can use {allowed_count} workspaces. List choices with `codex-router session default-workspace show`."
    )]
    Ambiguous {
        allowed_count: usize,
        hint: WorkspaceHint,
    },
    #[error(
        "DefaultNotAllowed: That workspace is unavailable as a default. This Mac can use {allowed_count} workspaces. List choices with `codex-router session default-workspace show`."
    )]
    DefaultNotAllowed {
        allowed_count: usize,
        hint: WorkspaceHint,
    },
    #[error("{RETIRED_SESSIONS}")]
    LegacySettingsSection,
    #[error(
        "NotEnrolled: This Mac has no active enrollment for this request. Check `codex-router enrollment status`."
    )]
    NotEnrolled,
    #[error(
        "CentralLinkUnavailable: Check `codex-router host status` and `codex-router enrollment status`. Retry when connected."
    )]
    CentralLinkUnavailable,
    #[error("EnrollmentEnded: check `codex-router enrollment status`")]
    EnrollmentEnded,
    #[error("EnrollmentMismatch: the enrolled link changed")]
    EnrollmentMismatch,
    #[error("EnrollmentUnreadable: check `codex-router enrollment status`")]
    EnrollmentUnreadable,
    #[error("Host stopping")]
    Stopping,
    #[error("workspace preference storage unavailable or corrupt")]
    Storage,
    #[error("Central refused the request")]
    CentralRefused,
    #[error("incomplete or inconsistent workspace directory")]
    DirectoryInvalid,
    #[error("Central call not reached")]
    NotReached,
    #[error("Central answer lost")]
    AnswerLost,
    #[error("expected an existing canonical directory")]
    InvalidFolder,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmissionSelection {
    pub choice: ResolvedWorkspace,
    pub machine_id: workspace_ids::MachineId,
    pub enrollment_id: fleet_identity_protocol::EnrollmentId,
    pub organization_id: fleet_identity_protocol::OrganizationId,
}
impl AdmissionSelection {
    pub(crate) fn new(binding: &WorkLinkEnrollment, choice: ResolvedWorkspace) -> Self {
        Self {
            choice,
            machine_id: binding.machine_id.clone(),
            enrollment_id: binding.enrollment_id.clone(),
            organization_id: binding.organization_id.clone(),
        }
    }
    pub(crate) fn matches(&self, binding: &WorkLinkEnrollment) -> bool {
        self.machine_id == binding.machine_id
            && self.enrollment_id == binding.enrollment_id
            && self.organization_id == binding.organization_id
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceCursor {
    pub snapshot: String,
    pub offset: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceAction {
    Select {
        session_id: String,
        harness: String,
        workspace_id: Option<WorkspaceId>,
        approval_id: Option<workspace_ids::SessionApprovalId>,
        cwd: String,
    },
    Poll {
        session_id: String,
        harness: String,
        workspace_id: WorkspaceId,
        approval_id: workspace_ids::SessionApprovalId,
    },
    Show {
        folder: String,
        cursor: Option<WorkspaceCursor>,
    },
    Set {
        folder: Option<String>,
        workspace_id: WorkspaceId,
    },
    Clear {
        folder: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceEntry {
    Allowed {
        workspace_id: WorkspaceId,
        name: String,
    },
    Folder {
        folder: String,
        workspace_id: WorkspaceId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacePage {
    pub snapshot: String,
    pub offset: usize,
    pub total: usize,
    pub entries: Vec<WorkspaceEntry>,
    pub mac_default: Option<WorkspaceId>,
    pub selection: Result<ResolvedWorkspace, WorkspaceSelectionError>,
    pub next: Option<WorkspaceCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceReply {
    Selected { selection: AdmissionSelection },
    Approval { approval: SessionApprovalSummary },
    Page { page: WorkspacePage },
    Set {},
    Cleared {},
    NotSet {},
    Refused { reason: WorkspaceSelectionError },
    RaiseUncertain {},
}
