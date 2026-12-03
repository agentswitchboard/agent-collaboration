//! Closed workspace vocabulary. Identity, transport and storage have other owners.
pub mod automation_timing;
pub mod central_mail;
mod entity_records;
mod item_references;
mod request_contract;
mod request_digest;
mod resolved_sender;
mod rule_commands;
mod rule_results;
pub mod s4a_wake_wire;
pub mod s4b_schedule_wire;
mod validated_values;
pub mod workspace_collaboration_wire;
pub use central_mail::NoticeCadence;
pub use request_contract::*;

pub use entity_records::*;
pub use item_references::*;
pub use request_digest::{DigestError, operation_content_digest};
pub use resolved_sender::{PersonDisplayName, ResolvedSender};
pub use rule_commands::*;
pub use rule_results::*;
pub use validated_values::*;

/// Opaque details remain JSON; command payloads and states stay typed.
pub fn encode_json(value: &impl serde::Serialize) -> Result<String, ValueValidationError> {
    serde_json::to_string(value).map_err(|_| ValueValidationError {
        field: "json",
        requirement: "cannot be encoded",
    })
}

/// Decode a typed JSON value symmetrically with [`encode_json`].
pub fn decode_json<T: serde::de::DeserializeOwned>(
    encoded: &str,
) -> Result<T, ValueValidationError> {
    serde_json::from_str(encoded).map_err(|_| ValueValidationError {
        field: "json",
        requirement: "cannot be decoded",
    })
}
pub use workspace_ids::{
    ActorIdentityId, AreaId, BacklogItemId, ChangeId, DeliverableId, DeliverableRoleId,
    DependencyId, InitiativeId, IssueId, LinkId, MessageId, PersonId, PostId, ProjectId,
    ProjectRoleId, ReadMarkId, ReferenceId, RequestId, ThreadId, ThreadMemberId, WorkLogEntryId,
    WorkLogTagId, WorkspaceCollaborationId, WorkspaceId,
};
