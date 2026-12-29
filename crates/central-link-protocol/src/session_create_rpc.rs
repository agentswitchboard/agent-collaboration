#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed RPC contracts for cross-Mac session creation over Central `CallMac`.
//!
//! Two callers can initiate [`CreateSessionRpc`]:
//! - a signed-in Owner over the Person WebSocket (`caller_session: None`, `delegate: false`),
//! - an authenticated live session over a Machine Link
//!   (`caller_session: Some(proof)`, `delegate` selects the kind).
//!
//! Central verifies authority and forwards [`ExecuteCreateSessionRpc`] over `CallMac` to the
//! target Mac carrying a single-use [`SessionCreateGrant`]. The Parent's `SessionSecret` is
//! never sent to the target Mac.

use crate::SessionRequestProof;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use workspace_ids::{CentralSessionId, MachineId, PersonId, SessionRef, WorkspaceId};

/// Maximum UTF-8 byte length of a remote-create `operation_id`.
pub const MAX_REMOTE_CREATE_OPERATION_ID_LEN: usize = 128;
/// Maximum UTF-8 byte length of a remote-create working directory or work root path.
pub const MAX_REMOTE_CREATE_PATH_LEN: usize = 4096;
/// Maximum UTF-8 byte length of a remote-create mode, model, or effort value.
pub const MAX_REMOTE_CREATE_SETTING_LEN: usize = 128;
/// Maximum number of explicit work roots carried by a remote-create request.
pub const MAX_REMOTE_CREATE_WORK_ROOTS: usize = 64;
/// Maximum UTF-8 byte length of a failure diagnostic message.
pub const MAX_REMOTE_CREATE_FAILURE_MESSAGE_LEN: usize = 512;

pub use fleet_identity_protocol::RemoteSessionAccess;

/// Returns `true` when `mode` is blank or spells a full-access / permission-bypass mode.
///
/// Enforced fail-closed on BOTH Central (before minting a grant or issuing `CallMac`)
/// and the target Mac (before spawning a provider process).
#[must_use]
pub fn is_forbidden_remote_mode(mode: &str) -> bool {
    let normalized = mode.trim();
    if normalized.is_empty() {
        return true;
    }
    let lowered = normalized.to_ascii_lowercase();
    matches!(
        lowered.as_str(),
        "bypasspermissions"
            | "bypass-permissions"
            | "bypass_permissions"
            | "danger-full-access"
            | "danger_full_access"
            | "dangerfullaccess"
            | "full-access"
            | "full_access"
            | "fullaccess"
            | "yolo"
    )
}

fn default_auto_mode() -> String {
    "auto".to_owned()
}

/// Caller request submitted to Central (`CentralCall::CreateSession`) from either a signed-in
/// Owner on the Person WebSocket or an authenticated live Parent session on a Machine Link.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRemoteSessionRequest {
    pub operation_id: String,
    pub target_machine_id: MachineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub agent_program: HarnessKind,
    pub working_directory: String,
    pub access: RemoteSessionAccess,
    #[serde(default = "default_auto_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_session: Option<SessionRequestProof>,
    pub delegate: bool,
}

impl<'de> Deserialize<'de> for CreateRemoteSessionRequest {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            operation_id: String,
            target_machine_id: MachineId,
            #[serde(default)]
            workspace_id: Option<WorkspaceId>,
            agent_program: HarnessKind,
            working_directory: String,
            access: RemoteSessionAccess,
            #[serde(default = "default_auto_mode")]
            mode: String,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            effort: Option<String>,
            #[serde(default)]
            fast: Option<String>,
            #[serde(default)]
            work_roots: Vec<String>,
            #[serde(default)]
            caller_session: Option<SessionRequestProof>,
            delegate: bool,
        }
        let wire: Wire = crate::link_typed_calls::named_map(input)?;
        validate_bounded_str(
            &wire.operation_id,
            "operationId",
            MAX_REMOTE_CREATE_OPERATION_ID_LEN,
        )
        .map_err(Input::Error::custom)?;
        validate_path(&wire.working_directory, "workingDirectory").map_err(Input::Error::custom)?;
        validate_bounded_str(&wire.mode, "mode", MAX_REMOTE_CREATE_SETTING_LEN)
            .map_err(Input::Error::custom)?;
        if let Some(model) = &wire.model {
            validate_bounded_str(model, "model", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        if let Some(effort) = &wire.effort {
            validate_bounded_str(effort, "effort", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        if let Some(fast) = &wire.fast {
            validate_bounded_str(fast, "fast", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        validate_work_roots(&wire.work_roots).map_err(Input::Error::custom)?;
        Ok(Self {
            operation_id: wire.operation_id,
            target_machine_id: wire.target_machine_id,
            workspace_id: wire.workspace_id,
            agent_program: wire.agent_program,
            working_directory: wire.working_directory,
            access: wire.access,
            mode: wire.mode,
            model: wire.model,
            effort: wire.effort,
            fast: wire.fast,
            work_roots: wire.work_roots,
            caller_session: wire.caller_session,
            delegate: wire.delegate,
        })
    }
}

/// Typed refusal reasons returned by Central or the target Mac during remote session creation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CreateRemoteSessionRefusal {
    AuthenticationRequired {},
    CallerMismatch {},
    WorkspaceRequired {},
    WorkspaceNotFound {},
    WorkspaceNotActive {},
    WorkspaceNotAllowed {},
    CrossWorkspaceDelegateDenied {},
    MachineOwnerNotMember {},
    CreatorNotAllowed {},
    ParentNotActive {},
    ParentIsDelegate {},
    FullAccessForbidden {},
    MachineOffline {},
    MachineRequiresUpdate { machine_label: String },
    MachineDoesNotHandleCreate {},
    UnsupportedProgram {},
    ExecutionFailed { message: String },
}

impl CreateRemoteSessionRefusal {
    /// Construct an [`Self::ExecutionFailed`] refusal with a bounded UTF-8 diagnostic message.
    #[must_use]
    pub fn execution_failed(message: impl Into<String>) -> Self {
        let mut text = message.into();
        if text.len() > MAX_REMOTE_CREATE_FAILURE_MESSAGE_LEN {
            let mut end = MAX_REMOTE_CREATE_FAILURE_MESSAGE_LEN;
            while !text.is_char_boundary(end) {
                end = end.saturating_sub(1);
            }
            text.truncate(end);
        }
        Self::ExecutionFailed { message: text }
    }
}

/// Authoritative target Host provider endpoint returned after remote creation.
///
/// Keeps the target Host's `serviceId` distinct from Central's enrolled `machineId`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteProviderEndpoint {
    pub service_id: String,
    pub endpoint_id: String,
}

impl<'de> Deserialize<'de> for RemoteProviderEndpoint {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            service_id: String,
            endpoint_id: String,
        }
        let wire: Wire = crate::link_typed_calls::named_map(input)?;
        validate_bounded_str(&wire.service_id, "serviceId", MAX_REMOTE_CREATE_SETTING_LEN)
            .map_err(Input::Error::custom)?;
        validate_bounded_str(
            &wire.endpoint_id,
            "endpointId",
            MAX_REMOTE_CREATE_SETTING_LEN,
        )
        .map_err(Input::Error::custom)?;
        Ok(Self {
            service_id: wire.service_id,
            endpoint_id: wire.endpoint_id,
        })
    }
}

/// Central's reply to [`CreateSessionRpc`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CreateRemoteSessionReply {
    Created {
        target: SessionRef,
        central_session_id: CentralSessionId,
        provider_endpoint: RemoteProviderEndpoint,
    },
    Refused {
        reason: CreateRemoteSessionRefusal,
    },
}

/// Caller-to-Central RPC for cross-Mac session creation (`"createSession"`).
pub struct CreateSessionRpc;

impl Rpc for CreateSessionRpc {
    type Target = OrganizationId;
    type Request = CreateRemoteSessionRequest;
    type Reply = CreateRemoteSessionReply;
}

impl IndependentReplyRpc for CreateSessionRpc {}

/// Exact physical machine enrollment targeted by Central's `CallMac(CreateSession)`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSessionTarget {
    pub organization_id: OrganizationId,
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
}

/// The creator identity bound into Central's `ExecuteCreateSession` dispatch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemoteCreateCreator {
    /// The signed-in Sign-in Person Central verified on the Person link
    /// (`data-and-access-spec` DA-R5). The target records this person, never
    /// its own configured Owner.
    Person { person_id: PersonId },
    OrdinarySessionCreator {
        creator_central_session_id: CentralSessionId,
    },
    ParentSession {
        parent_central_session_id: CentralSessionId,
    },
}

/// Central-to-Mac execution payload (`MacCall::CreateSession`).
///
/// Carries a single-use [`SessionCreateGrant`] bound to the target machine/enrollment,
/// workspace, program, and session kind. Never carries a Parent session's secret.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecuteCreateSession {
    pub operation_id: String,
    pub grant: SessionCreateGrant,
    pub workspace_id: WorkspaceId,
    pub agent_program: HarnessKind,
    pub working_directory: String,
    pub access: RemoteSessionAccess,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_roots: Vec<String>,
    pub creator: RemoteCreateCreator,
}

impl<'de> Deserialize<'de> for ExecuteCreateSession {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            operation_id: String,
            grant: SessionCreateGrant,
            workspace_id: WorkspaceId,
            agent_program: HarnessKind,
            working_directory: String,
            access: RemoteSessionAccess,
            mode: String,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            effort: Option<String>,
            #[serde(default)]
            fast: Option<String>,
            #[serde(default)]
            work_roots: Vec<String>,
            creator: RemoteCreateCreator,
        }
        let wire: Wire = crate::link_typed_calls::named_map(input)?;
        validate_bounded_str(
            &wire.operation_id,
            "operationId",
            MAX_REMOTE_CREATE_OPERATION_ID_LEN,
        )
        .map_err(Input::Error::custom)?;
        validate_path(&wire.working_directory, "workingDirectory").map_err(Input::Error::custom)?;
        validate_bounded_str(&wire.mode, "mode", MAX_REMOTE_CREATE_SETTING_LEN)
            .map_err(Input::Error::custom)?;
        if let Some(model) = &wire.model {
            validate_bounded_str(model, "model", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        if let Some(effort) = &wire.effort {
            validate_bounded_str(effort, "effort", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        if let Some(fast) = &wire.fast {
            validate_bounded_str(fast, "fast", MAX_REMOTE_CREATE_SETTING_LEN)
                .map_err(Input::Error::custom)?;
        }
        validate_work_roots(&wire.work_roots).map_err(Input::Error::custom)?;
        Ok(Self {
            operation_id: wire.operation_id,
            grant: wire.grant,
            workspace_id: wire.workspace_id,
            agent_program: wire.agent_program,
            working_directory: wire.working_directory,
            access: wire.access,
            mode: wire.mode,
            model: wire.model,
            effort: wire.effort,
            fast: wire.fast,
            work_roots: wire.work_roots,
            creator: wire.creator,
        })
    }
}

/// Target Mac's reply to [`ExecuteCreateSessionRpc`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ExecuteCreateSessionReply {
    Created {
        session: SessionRef,
        central_session_id: CentralSessionId,
        provider_endpoint: RemoteProviderEndpoint,
    },
    Refused {
        reason: CreateRemoteSessionRefusal,
    },
}

/// Central-to-Mac RPC for executing a remotely authorized session creation (`"createSession"`).
pub struct ExecuteCreateSessionRpc;

impl Rpc for ExecuteCreateSessionRpc {
    type Target = CreateSessionTarget;
    type Request = ExecuteCreateSession;
    type Reply = ExecuteCreateSessionReply;
}

impl IndependentReplyRpc for ExecuteCreateSessionRpc {}

impl crate::MacCallReply {
    #[must_use]
    pub fn create_session(target: CreateSessionTarget, body: ExecuteCreateSessionReply) -> Self {
        <ExecuteCreateSessionRpc as crate::MacLinkRpc>::reply(fleet_rpc::Envelope { target, body })
    }
}

fn validate_bounded_str(value: &str, field: &'static str, max_len: usize) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if value.len() > max_len {
        return Err(format!("{field} exceeds maximum length of {max_len} bytes"));
    }
    if value.contains('\0') {
        return Err(format!("{field} must not contain NUL bytes"));
    }
    Ok(())
}

fn validate_path(value: &str, field: &'static str) -> Result<(), String> {
    validate_bounded_str(value, field, MAX_REMOTE_CREATE_PATH_LEN)
}

fn validate_work_roots(roots: &[String]) -> Result<(), String> {
    if roots.len() > MAX_REMOTE_CREATE_WORK_ROOTS {
        return Err(format!(
            "workRoots exceeds maximum count of {MAX_REMOTE_CREATE_WORK_ROOTS}"
        ));
    }
    for root in roots {
        validate_path(root, "workRoots[]")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "session_create_rpc_test.rs"]
mod tests;
