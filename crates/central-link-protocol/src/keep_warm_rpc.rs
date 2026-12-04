#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Prompt-cache keep-warm RPC on the authenticated organization machine link.
//!
//! Central owns the compiled provider defaults and sparse `keep_warm_overrides` rows.
//! External callers prove their live session identity (`KeepWarmCallRequest::Session`),
//! while enrolled Mac runtimes perform read-only effective lookups for sessions registered
//! on their own machine (`KeepWarmCallRequest::ResolveForRegisteredSession`).
pub use fleet_identity_protocol::{HarnessKind, OrganizationId, SessionSecret};
use fleet_rpc::{CorrelatedRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::{self, Debug};
pub use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};
pub use workspace_model::Timestamp;

/// Maximum overrides returned in one listed page (matches `fleet_wakes::KEEP_WARM_PAGE_MAX`).
pub const KEEP_WARM_PAGE_MAX: u16 = 100;
/// Default page size when `limit` is omitted on `List`.
pub const KEEP_WARM_DEFAULT_PAGE_SIZE: u16 = 50;
/// Allowed cadence range for warming interval (minutes).
pub const KEEP_WARM_EVERY_MINUTES: std::ops::RangeInclusive<u16> = 1..=1_440;
/// Allowed cadence range for keep-warm window (hours).
pub const KEEP_WARM_FOR_HOURS: std::ops::RangeInclusive<u16> = 1..=168;

/// Scope addressed by a keep-warm override.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum KeepWarmScopeWire {
    Org { id: OrganizationId },
    Workspace { id: WorkspaceId },
    Machine { id: MachineId },
    Session { id: CentralSessionId },
}

impl KeepWarmScopeWire {
    fn sort_key(&self) -> (&'static str, &str) {
        match self {
            Self::Org { id } => ("org", id.as_str()),
            Self::Workspace { id } => ("workspace", id.as_str()),
            Self::Machine { id } => ("machine", id.as_str()),
            Self::Session { id } => ("session", id.as_str()),
        }
    }
}

impl<'de> Deserialize<'de> for KeepWarmScopeWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
        enum NamedScope {
            Org { id: OrganizationId },
            Workspace { id: WorkspaceId },
            Machine { id: MachineId },
            Session { id: CentralSessionId },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedScope::Org { id } => Self::Org { id },
            NamedScope::Workspace { id } => Self::Workspace { id },
            NamedScope::Machine { id } => Self::Machine { id },
            NamedScope::Session { id } => Self::Session { id },
        })
    }
}

/// Enabled/disabled keep-warm policy carried on the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmPolicyWire {
    Disabled {},
    Enabled { every_minutes: u16, for_hours: u16 },
}

impl KeepWarmPolicyWire {
    #[must_use]
    pub fn cadence_valid(self) -> bool {
        match self {
            Self::Disabled {} => true,
            Self::Enabled {
                every_minutes,
                for_hours,
            } => {
                KEEP_WARM_EVERY_MINUTES.contains(&every_minutes)
                    && KEEP_WARM_FOR_HOURS.contains(&for_hours)
            }
        }
    }
}

impl<'de> Deserialize<'de> for KeepWarmPolicyWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedPolicy {
            Disabled {},
            Enabled { every_minutes: u16, for_hours: u16 },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedPolicy::Disabled {} => Self::Disabled {},
            NamedPolicy::Enabled {
                every_minutes,
                for_hours,
            } => Self::Enabled {
                every_minutes,
                for_hours,
            },
        })
    }
}

/// Keyset cursor for deterministic `List` pagination.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmOverrideKeyWire {
    pub scope: KeepWarmScopeWire,
    pub harness: HarnessKind,
}

impl KeepWarmOverrideKeyWire {
    fn sort_key(&self) -> (&'static str, &str, &'static str) {
        let (kind, scope_id) = self.scope.sort_key();
        (kind, scope_id, harness_wire_str(&self.harness))
    }
}

fn harness_wire_str(harness: &HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Claude => "claude",
        HarnessKind::Codex => "codex",
        HarnessKind::Cursor => "cursor",
        HarnessKind::Antigravity => "antigravity",
    }
}

impl<'de> Deserialize<'de> for KeepWarmOverrideKeyWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedKey {
            scope: KeepWarmScopeWire,
            harness: HarnessKind,
        }
        let fields: NamedKey = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            scope: fields.scope,
            harness: fields.harness,
        })
    }
}

/// One stored keep-warm override returned by Central.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmOverrideView {
    pub override_id: String,
    pub scope: KeepWarmScopeWire,
    pub harness: HarnessKind,
    pub policy: KeepWarmPolicyWire,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl KeepWarmOverrideView {
    #[must_use]
    pub fn key(&self) -> KeepWarmOverrideKeyWire {
        KeepWarmOverrideKeyWire {
            scope: self.scope.clone(),
            harness: self.harness.clone(),
        }
    }
}

impl<'de> Deserialize<'de> for KeepWarmOverrideView {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedView {
            override_id: String,
            scope: KeepWarmScopeWire,
            harness: HarnessKind,
            policy: KeepWarmPolicyWire,
            created_at: Timestamp,
            updated_at: Timestamp,
        }
        let fields: NamedView = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            override_id: fields.override_id,
            scope: fields.scope,
            harness: fields.harness,
            policy: fields.policy,
            created_at: fields.created_at,
            updated_at: fields.updated_at,
        })
    }
}

/// Provenance of an effective keep-warm policy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmSourceWire {
    CompiledDefault {},
    Override {
        scope: KeepWarmScopeWire,
        override_id: String,
    },
}

impl<'de> Deserialize<'de> for KeepWarmSourceWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedSource {
            CompiledDefault {},
            Override {
                scope: KeepWarmScopeWire,
                override_id: String,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedSource::CompiledDefault {} => Self::CompiledDefault {},
            NamedSource::Override { scope, override_id } => Self::Override { scope, override_id },
        })
    }
}

/// Authoritative subject tuple for which Central resolved an effective keep-warm policy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSubjectView {
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub machine_id: MachineId,
    pub session_id: CentralSessionId,
    pub harness: HarnessKind,
}

impl<'de> Deserialize<'de> for KeepWarmSubjectView {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedSubject {
            organization_id: OrganizationId,
            workspace_id: WorkspaceId,
            machine_id: MachineId,
            session_id: CentralSessionId,
            harness: HarnessKind,
        }
        let fields: NamedSubject = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            organization_id: fields.organization_id,
            workspace_id: fields.workspace_id,
            machine_id: fields.machine_id,
            session_id: fields.session_id,
            harness: fields.harness,
        })
    }
}

/// Resolved effective policy for one registered session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectiveKeepWarmView {
    pub subject: KeepWarmSubjectView,
    pub policy: KeepWarmPolicyWire,
    pub source: KeepWarmSourceWire,
}

impl<'de> Deserialize<'de> for EffectiveKeepWarmView {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedEffective {
            subject: KeepWarmSubjectView,
            policy: KeepWarmPolicyWire,
            source: KeepWarmSourceWire,
        }
        let fields: NamedEffective = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            subject: fields.subject,
            policy: fields.policy,
            source: fields.source,
        })
    }
}

/// One keep-warm operation requested by an authenticated live session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmOperation {
    Set {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
        policy: KeepWarmPolicyWire,
    },
    Clear {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<KeepWarmOverrideKeyWire>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u16>,
    },
    ResolveEffective {
        session_id: CentralSessionId,
    },
}

impl<'de> Deserialize<'de> for KeepWarmOperation {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "operation",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedOperation {
            Set {
                scope: KeepWarmScopeWire,
                harness: HarnessKind,
                policy: KeepWarmPolicyWire,
            },
            Clear {
                scope: KeepWarmScopeWire,
                harness: HarnessKind,
            },
            List {
                #[serde(default)]
                after: Option<KeepWarmOverrideKeyWire>,
                #[serde(default)]
                limit: Option<u16>,
            },
            ResolveEffective {
                session_id: CentralSessionId,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedOperation::Set {
                scope,
                harness,
                policy,
            } => Self::Set {
                scope,
                harness,
                policy,
            },
            NamedOperation::Clear { scope, harness } => Self::Clear { scope, harness },
            NamedOperation::List { after, limit } => Self::List { after, limit },
            NamedOperation::ResolveEffective { session_id } => {
                Self::ResolveEffective { session_id }
            }
        })
    }
}

/// Authenticated keep-warm RPC request carried on the machine link.
#[derive(Clone, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "caller",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmCallRequest {
    /// External caller proving its live Central session secret.
    Session {
        session_id: CentralSessionId,
        secret: SessionSecret,
        operation: KeepWarmOperation,
    },
    /// Read-only effective lookup issued by the Router runtime for a session registered on
    /// this enrolled machine. Never authorizes mutations or list queries.
    ResolveForRegisteredSession { session_id: CentralSessionId },
}

impl Debug for KeepWarmCallRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session {
                session_id,
                operation,
                ..
            } => formatter
                .debug_struct("KeepWarmCallRequest::Session")
                .field("session_id", session_id)
                .field("operation", operation)
                .finish_non_exhaustive(),
            Self::ResolveForRegisteredSession { session_id } => formatter
                .debug_struct("KeepWarmCallRequest::ResolveForRegisteredSession")
                .field("session_id", session_id)
                .finish(),
        }
    }
}

impl<'de> Deserialize<'de> for KeepWarmCallRequest {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "caller",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedCall {
            Session {
                session_id: CentralSessionId,
                secret: SessionSecret,
                operation: KeepWarmOperation,
            },
            ResolveForRegisteredSession {
                session_id: CentralSessionId,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedCall::Session {
                session_id,
                secret,
                operation,
            } => Self::Session {
                session_id,
                secret,
                operation,
            },
            NamedCall::ResolveForRegisteredSession { session_id } => {
                Self::ResolveForRegisteredSession { session_id }
            }
        })
    }
}

/// Answered payload for one keep-warm command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmAnswer {
    Set {
        #[serde(rename = "override")]
        override_row: KeepWarmOverrideView,
    },
    Cleared {
        cleared: bool,
    },
    Listed {
        overrides: Vec<KeepWarmOverrideView>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<KeepWarmOverrideKeyWire>,
    },
    Effective {
        effective: EffectiveKeepWarmView,
    },
}

impl<'de> Deserialize<'de> for KeepWarmAnswer {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedAnswer {
            Set {
                #[serde(rename = "override")]
                override_row: KeepWarmOverrideView,
            },
            Cleared {
                cleared: bool,
            },
            Listed {
                overrides: Vec<KeepWarmOverrideView>,
                #[serde(default)]
                next: Option<KeepWarmOverrideKeyWire>,
            },
            Effective {
                effective: EffectiveKeepWarmView,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedAnswer::Set { override_row } => Self::Set { override_row },
            NamedAnswer::Cleared { cleared } => Self::Cleared { cleared },
            NamedAnswer::Listed { overrides, next } => Self::Listed { overrides, next },
            NamedAnswer::Effective { effective } => Self::Effective { effective },
        })
    }
}

/// Stable refusal codes for keep-warm command rejections.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum KeepWarmRefusalCode {
    WrongOrganization,
    ScopeNotFound,
    InvalidCadence,
    InvalidPageSize,
    InvalidIdentifier,
    TimeOutOfRange,
}

/// Result of one keep-warm command.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmResult {
    Answered {
        answer: KeepWarmAnswer,
    },
    Refused {
        code: KeepWarmRefusalCode,
        message: String,
    },
}

impl<'de> Deserialize<'de> for KeepWarmResult {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum NamedResult {
            Answered {
                answer: KeepWarmAnswer,
            },
            Refused {
                code: KeepWarmRefusalCode,
                message: String,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedResult::Answered { answer } => Self::Answered { answer },
            NamedResult::Refused { code, message } => Self::Refused { code, message },
        })
    }
}

/// Wire reply for `KeepWarmCommandRpc`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmCommandReply {
    pub result: KeepWarmResult,
}

impl<'de> Deserialize<'de> for KeepWarmCommandReply {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedReply {
            result: KeepWarmResult,
        }
        let fields: NamedReply = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            result: fields.result,
        })
    }
}

/// Request facts remembered so the reply is accepted only when it correlates strictly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmReplyContext {
    Set {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
        policy: KeepWarmPolicyWire,
    },
    Clear,
    List {
        after: Option<KeepWarmOverrideKeyWire>,
        limit: usize,
    },
    ResolveEffective {
        session_id: CentralSessionId,
    },
}

/// A keep-warm reply did not match the correlated request it claimed to answer.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("keep-warm reply did not match the correlated request")]
pub struct KeepWarmReplyMismatch;

fn is_canonical_uuid_v7(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version() == Some(uuid::Version::SortRand)
            && id.get_variant() == uuid::Variant::RFC4122
            && id.hyphenated().to_string() == value
    })
}

/// Correlated RPC for prompt-cache keep-warm commands on the machine link.
pub struct KeepWarmCommandRpc;

impl Rpc for KeepWarmCommandRpc {
    type Target = OrganizationId;
    type Request = KeepWarmCallRequest;
    type Reply = KeepWarmCommandReply;
}

impl CorrelatedRpc for KeepWarmCommandRpc {
    type ReplyContext = KeepWarmReplyContext;
    type CheckedReply = KeepWarmCommandReply;
    type InvalidReply = KeepWarmReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        match request {
            KeepWarmCallRequest::Session { operation, .. } => match operation {
                KeepWarmOperation::Set {
                    scope,
                    harness,
                    policy,
                } => KeepWarmReplyContext::Set {
                    scope: scope.clone(),
                    harness: harness.clone(),
                    policy: *policy,
                },
                KeepWarmOperation::Clear { .. } => KeepWarmReplyContext::Clear,
                KeepWarmOperation::List { after, limit } => KeepWarmReplyContext::List {
                    after: after.clone(),
                    limit: usize::from(limit.unwrap_or(KEEP_WARM_DEFAULT_PAGE_SIZE)),
                },
                KeepWarmOperation::ResolveEffective { session_id } => {
                    KeepWarmReplyContext::ResolveEffective {
                        session_id: session_id.clone(),
                    }
                }
            },
            KeepWarmCallRequest::ResolveForRegisteredSession { session_id } => {
                KeepWarmReplyContext::ResolveEffective {
                    session_id: session_id.clone(),
                }
            }
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        let KeepWarmResult::Answered { ref answer } = reply.result else {
            return Ok(reply);
        };
        let matched = match (context, answer) {
            (
                KeepWarmReplyContext::Set {
                    scope,
                    harness,
                    policy,
                },
                KeepWarmAnswer::Set { override_row },
            ) => {
                is_canonical_uuid_v7(&override_row.override_id)
                    && override_row.scope == scope
                    && override_row.harness == harness
                    && override_row.policy == policy
                    && override_row.policy.cadence_valid()
            }
            (KeepWarmReplyContext::Clear, KeepWarmAnswer::Cleared { .. }) => true,
            (
                KeepWarmReplyContext::List { after, limit },
                KeepWarmAnswer::Listed { overrides, next },
            ) => {
                let within_limit =
                    overrides.len() <= limit && limit <= usize::from(KEEP_WARM_PAGE_MAX);
                let mut previous = after.as_ref().map(KeepWarmOverrideKeyWire::sort_key);
                let rows_valid = overrides.iter().all(|row| {
                    let (kind, scope_id) = row.scope.sort_key();
                    let current = (kind, scope_id, harness_wire_str(&row.harness));
                    let strictly_after = previous.is_none_or(|prev| current > prev);
                    previous = Some(current);
                    strictly_after
                        && is_canonical_uuid_v7(&row.override_id)
                        && row.policy.cadence_valid()
                });
                let cursor_valid = match next {
                    None => true,
                    Some(cursor) => {
                        overrides.len() == limit
                            && overrides.last().is_some_and(|last| last.key() == *cursor)
                    }
                };
                within_limit && rows_valid && cursor_valid
            }
            (
                KeepWarmReplyContext::ResolveEffective { session_id },
                KeepWarmAnswer::Effective { effective },
            ) => {
                let subject_matches = effective.subject.session_id == session_id;
                let source_valid = match &effective.source {
                    KeepWarmSourceWire::CompiledDefault {} => true,
                    KeepWarmSourceWire::Override { scope, override_id } => {
                        let scope_matches = match scope {
                            KeepWarmScopeWire::Org { id } => {
                                *id == effective.subject.organization_id
                            }
                            KeepWarmScopeWire::Workspace { id } => {
                                *id == effective.subject.workspace_id
                            }
                            KeepWarmScopeWire::Machine { id } => {
                                *id == effective.subject.machine_id
                            }
                            KeepWarmScopeWire::Session { id } => *id == session_id,
                        };
                        scope_matches && is_canonical_uuid_v7(override_id)
                    }
                };
                subject_matches && source_valid && effective.policy.cadence_valid()
            }
            (
                KeepWarmReplyContext::Set { .. }
                | KeepWarmReplyContext::Clear
                | KeepWarmReplyContext::List { .. }
                | KeepWarmReplyContext::ResolveEffective { .. },
                KeepWarmAnswer::Set { .. }
                | KeepWarmAnswer::Cleared { .. }
                | KeepWarmAnswer::Listed { .. }
                | KeepWarmAnswer::Effective { .. },
            ) => false,
        };
        if matched {
            Ok(reply)
        } else {
            Err(KeepWarmReplyMismatch)
        }
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

#[cfg(test)]
#[path = "keep_warm_rpc_test.rs"]
mod tests;
