#![forbid(unsafe_code)]
//! Human workspace membership vocabulary owned by Central
//! (`workspace-collaboration/DEL-04`; `initiative/D116`, `D119`, `D123`).
//!
//! Every closed value here has one wire spelling (camelCase) and one stored
//! spelling (snake_case, the text in migration 0028's columns). Stored rows are
//! decoded through `from_stored` and fail loudly on any other text; SQL holds
//! no enum CHECK constraints (AGENTS.md).

mod join_request_values;
mod membership_generation;
mod stored_codes;
mod stored_membership;
mod workspace_role;

pub use join_request_values::{
    InvalidJoinNote, JOIN_NOTE_MAX_CHARACTERS, JoinNote, JoinRequestOutcomeError,
    JoinRequestResolution, JoinRequestState,
};
pub use membership_generation::{MembershipGeneration, MembershipGenerationError};
pub(crate) use stored_codes::stored_code;
pub use stored_codes::{
    DurableActionKind, GovernanceActorKind, GovernanceEventAction, GovernanceSubjectKind,
    MemberEventAction, MemberEventOrigin, MembershipAddedVia, MembershipState, UnknownStoredCode,
};
pub use stored_membership::{MembershipColumn, StoredMembershipColumns, ValidatedMembership};
pub use workspace_role::{WorkspacePermission, WorkspacePermissionSet, WorkspaceRole};
