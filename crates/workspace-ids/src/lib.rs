//! Workspace identifiers validate identity only; central owns minting and order.
use serde::{Deserialize, Serialize};

mod session_read_address;
mod uuid_identifiers;

pub use session_read_address::{
    AttachmentGeneration, AttachmentGenerationError, SessionReadAddress,
};

#[cfg(test)]
use uuid_identifiers::assert_uuid_v7_identifier_schemas;
pub use uuid_identifiers::{
    ActorIdentityId, ApprovalRequestId, AreaId, AutomationId, BacklogItemId, BotSessionId,
    CentralSessionId, ChangeId, DeliverableId, DeliverableRoleId, DependencyId, HistoryId,
    IdValidationError, InitiativeId, InitiativeProjectId, IssueId, JoinRequestId, LinkId,
    MachineId, McpAccountId, McpAttachmentId, McpAuditEventId, McpCeremonyId, McpConnectorId,
    McpDispatchLeaseId, McpOperationId, McpPermissionEventId, McpPolicyProposalId,
    McpSubjectGrantId, McpToolApprovalId, McpToolRuleId, MembershipId, MessageId,
    NotificationWindowId, NotificationWindowItemId, PersonId, PinId, PostAddresseeId, PostId,
    ProjectId, ProjectRoleId, ReadMarkId, ReferenceId, RequestId, RouterRunId, SearchResultId,
    SessionApprovalId, SessionOperationId, SessionOperationIdError, SideLeaseId, SideSessionId,
    ThreadId, ThreadMemberId, TicketAuthoritySyncId, TicketSigningKeyId, WakeId, WorkLogEntryId,
    WorkLogTagId, WorkspaceBotId, WorkspaceCollaborationId, WorkspaceId,
};

/// One agent conversation, as its provider (Claude Code, Codex) minted it:
/// stored as given, 1 to 4096 UTF-8 bytes without NUL.
#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("minLength" = 1, "maxLength" = 4096, "pattern" = r"^[^\u0000]+$", "x-maxUtf8Bytes" = 4096))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SessionId(String);
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("SessionId must contain 1 to 4096 UTF-8 bytes without NUL")]
pub struct SessionIdError;
impl TryFrom<String> for SessionId {
    type Error = SessionIdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || value.len() > 4096 || value.contains('\0') {
            return Err(SessionIdError);
        }
        Ok(Self(value))
    }
}
impl std::str::FromStr for SessionId {
    type Err = SessionIdError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}
impl From<SessionId> for String {
    fn from(value: SessionId) -> Self {
        value.0
    }
}
impl std::fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl SessionId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The one session address (owner, 2026-11-18): the Router install that holds
/// the session, by its machine id, and the provider's session id. Used on the
/// wire, at central and by agents. It has no endpoint: which harness holds a
/// session is the Router's own business.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct SessionRef {
    pub machine_id: MachineId,
    pub session_id: SessionId,
}

impl<'de> Deserialize<'de> for SessionRef {
    fn deserialize<Decoder: serde::Deserializer<'de>>(
        decoder: Decoder,
    ) -> Result<Self, Decoder::Error> {
        struct SessionAddressReader;

        impl<'de> serde::de::Visitor<'de> for SessionAddressReader {
            type Value = SessionRef;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a named session address")
            }

            fn visit_map<Map: serde::de::MapAccess<'de>>(
                self,
                fields: Map,
            ) -> Result<Self::Value, Map::Error> {
                #[derive(Deserialize)]
                #[serde(remote = "SessionRef", rename_all = "camelCase", deny_unknown_fields)]
                struct AddressFields {
                    machine_id: MachineId,
                    session_id: SessionId,
                }

                AddressFields::deserialize(serde::de::value::MapAccessDeserializer::new(fields))
            }
        }

        decoder.deserialize_map(SessionAddressReader)
    }
}

/// The local admission owner records the exact session allowed to use one Mac's message tools.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmittedLocalSession(SessionRef);

impl AdmittedLocalSession {
    /// Used by the local message admission owner after its v0 session lookup succeeds.
    pub fn admitted_by_local_session_directory(address: SessionRef) -> Self {
        Self(address)
    }

    pub fn address(&self) -> &SessionRef {
        &self.0
    }
}

#[cfg(test)]
#[path = "identifier_test.rs"]
mod tests;
