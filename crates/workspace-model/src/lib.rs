//! Closed workspace vocabulary. Identity, transport and storage have other owners.
pub mod automation_timing;
pub mod central_mail;
mod entity_records;
mod item_references;
pub mod mcp_control_plane;
pub mod message_wait;
pub mod owner_decision;
mod request_contract;
mod request_digest;
mod resolved_sender;
mod rule_commands;
mod rule_results;
pub mod s4a_wake_wire;
pub mod s4b_schedule_wire;
mod validated_values;
pub mod workspace_bot_wire;
pub mod workspace_collaboration_wire;
pub mod workspace_membership;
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
pub use workspace_ids::{
    ActorIdentityId, ApprovalRequestId, AreaId, BacklogItemId, BotSessionId, ChangeId,
    DeliverableId, DeliverableRoleId, DependencyId, InitiativeId, InitiativeProjectId, IssueId,
    LinkId, MachineId, MessageId, PersonId, PostAddresseeId, PostId, ProjectId, ProjectRoleId,
    ReadMarkId, ReferenceId, RequestId, SessionId, SessionRef, ThreadId, ThreadMemberId,
    WorkLogEntryId, WorkLogTagId, WorkspaceBotId, WorkspaceCollaborationId, WorkspaceId,
};
