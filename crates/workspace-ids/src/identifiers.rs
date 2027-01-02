//! Canonical lowercase RFC UUIDv7 workspace identifiers.
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{field} must be a canonical lowercase RFC UUIDv7")]
pub struct IdValidationError {
    pub field: &'static str,
}

const UUID_V7_PATTERN: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";

fn parse_canonical_uuid_v7(
    value: String,
    field: &'static str,
) -> Result<String, IdValidationError> {
    let invalid = || IdValidationError { field };
    let parsed = Uuid::parse_str(&value).map_err(|_| invalid())?;
    if parsed.get_version_num() != 7
        || parsed.get_variant() != Variant::RFC4122
        || parsed.hyphenated().to_string() != value
    {
        return Err(invalid());
    }
    Ok(value)
}

// Ported from message-board::board_identity, without the system-clock mint API.
macro_rules! workspace_identifiers {
    ($($(#[$attribute:meta])* $name:ident $(=> $error:ident)?),+ $(,)?) => {$ (
        #[derive(
            Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(try_from = "String", into = "String")]
        #[schemars(extend("pattern" = UUID_V7_PATTERN))]
        $(#[$attribute])*
        pub struct $name(String);

        workspace_identifiers!(@conversion $name $(=> $error)?);
        impl From<$name> for String { fn from(value: $name) -> Self { value.0 } }
        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }
        impl $name {
            #[must_use] pub fn as_str(&self) -> &str { &self.0 }
        }
    )+

        #[cfg(test)]
        pub(crate) fn assert_uuid_v7_identifier_schemas() {
            $(
                let schema = schemars::schema_for!($name);
                assert_eq!(
                    schema.get("type").and_then(serde_json::Value::as_str),
                    Some("string"),
                    "{} schema type",
                    stringify!($name),
                );
                assert_eq!(
                    schema.get("pattern").and_then(serde_json::Value::as_str),
                    Some(UUID_V7_PATTERN),
                    "{} schema pattern",
                    stringify!($name),
                );
            )+
        }
    };
    (@conversion $name:ident) => {
        impl TryFrom<String> for $name {
            type Error = IdValidationError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                parse_canonical_uuid_v7(value, stringify!($name)).map(Self)
            }
        }
        impl std::str::FromStr for $name {
            type Err = IdValidationError;
            fn from_str(value: &str) -> Result<Self, Self::Err> { Self::try_from(value.to_owned()) }
        }
    };
    (@conversion $name:ident => $error:ident) => {
        impl TryFrom<String> for $name {
            type Error = $error;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                let parsed = Uuid::parse_str(&value).map_err(|_| $error::Malformed)?;
                if parsed.get_version_num() != 7 {
                    return Err($error::WrongVersion);
                }
                if parsed.get_variant() != Variant::RFC4122 {
                    return Err($error::WrongVariant);
                }
                if parsed.hyphenated().to_string() != value {
                    return Err($error::NonCanonical);
                }
                Ok(Self(value))
            }
        }
        impl std::str::FromStr for $name {
            type Err = $error;
            fn from_str(value: &str) -> Result<Self, Self::Err> { Self::try_from(value.to_owned()) }
        }
    };
}

workspace_identifiers!(
    /// One workspace in central's directory.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    WorkspaceId,
    /// One bilateral collaboration between two distinct workspaces (`workspace-collaboration/D1`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    WorkspaceCollaborationId,
    /// One registered Workspace bot identity (`workspace-collaboration/D2`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    WorkspaceBotId,
    /// One internal session owned by a Workspace bot, strictly outside `actor_machine_sessions`.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    BotSessionId,
    /// One idempotent caller-supplied request or operation identifier.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    RequestId,
    SideLeaseId,
    SideSessionId,
    /// The Router install's durable identity, shared with central.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    MachineId,
    /// One Router process run registered with central.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    RouterRunId,
    /// One approval request raised by a Router.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    ApprovalRequestId,
    /// One non-renewable provider approval grant.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    ApprovalGrantLeaseId,
    /// One grant countdown on a particular Router run.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    ApprovalGrantLeaseActivationId,
    /// The never-reused Central identity of one provider session incarnation.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    CentralSessionId,
    /// One operation on a session, made by the caller before it sends, so a repeat can be recognised.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    SessionOperationId => SessionOperationIdError,
    /// One person known to Sign-in; Central never mints it.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    PersonId,
    /// One person's membership row in one workspace (`workspace-collaboration/DEL-04`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    MembershipId,
    /// One Ask-to-Join request: the `approval_id` of a `workspace_join` durable
    /// action approval (`initiative/D119`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    JoinRequestId,
    /// One session admission or full-access durable action approval: its
    /// approval id (`initiative/D119`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    SessionApprovalId,
    /// One Router-minted saved history of a session; a destructive replacement makes a new one.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    HistoryId,
    /// One Router-issued page pin: a short-lived lease on a session history cut at one event.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    PinId,
    /// One Router-held, short-lived search result set a reader pages through.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    SearchResultId,
    AreaId,
    ProjectId,
    InitiativeId,
    InitiativeProjectId,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    ActorIdentityId,
    ProjectRoleId,
    DeliverableId,
    DeliverableRoleId,
    DependencyId,
    IssueId,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    ThreadId,
    ThreadMemberId,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    PostId,
    PostAddresseeId,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    WorkLogEntryId,
    WorkLogTagId,
    BacklogItemId,
    ReferenceId,
    LinkId,
    ChangeId,
    ReadMarkId,
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    MessageId,
    NotificationWindowId,
    NotificationWindowItemId,
    WakeId,
    AutomationId,
    /// One ticket-authority sync session a subscriber opens; Central echoes it on every frame
    /// of that session (`sessions/DEL-23`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    TicketAuthoritySyncId,
    /// One Central workspace-capability ticket signing key (`kid`).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    TicketSigningKeyId,
    /// One registered external MCP server or SaaS API (`switchboard-mcp-portal` E2).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpConnectorId,
    /// One connected upstream account's non-secret metadata (E4); Vault keys its
    /// sealed credential by the same id.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpAccountId,
    /// One OAuth connect ceremony Central authorized to activate an account.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpCeremonyId,
    /// One workspace's explicit opt-in to a connector (E3).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpAttachmentId,
    /// One per-machine, per-bot or per-person narrowing grant on an attachment.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpSubjectGrantId,
    /// One exact-tool policy rule (E5).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpToolRuleId,
    /// One preview -> confirm policy proposal (E8).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpPolicyProposalId,
    /// One append-only permission change event.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpPermissionEventId,
    /// One tool-call operation (E6).
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpOperationId,
    /// One `mcp_tool_call` durable action approval (E7): its approval id.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpToolApprovalId,
    /// One dispatch lease Central grants when it arms an operation.
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]
    McpDispatchLeaseId,
    /// One operation audit log row.
    McpAuditEventId
);

/// The session operation ID parser returns this when supplied text is not a canonical RFC UUIDv7.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionOperationIdError {
    /// The input does not parse as a UUID.
    #[error("SessionOperationId is not UUID text")]
    Malformed,
    /// The UUID's version is not 7.
    #[error("SessionOperationId UUID version must be 7")]
    WrongVersion,
    /// The UUID does not use the RFC 4122 variant.
    #[error("SessionOperationId UUID variant must be RFC 4122")]
    WrongVariant,
    /// The text differs from the UUID's lowercase hyphenated spelling.
    #[error("SessionOperationId must use lowercase hyphenated UUID text")]
    NonCanonical,
}
