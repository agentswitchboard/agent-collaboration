#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Prompt-cache keep-warm RPC on the authenticated organization machine link (initiative/D99).
//!
//! Central owns the compiled provider defaults and sparse `keep_warm_overrides` rows.
//! Enrolled Macs resolve effective keep-warm policy (`session -> machine -> workspace -> org ->
//! compiled default`) and manage overrides through this correlated RPC.
pub use fleet_identity_protocol::{HarnessKind, OrganizationId};
use fleet_rpc::{CorrelatedRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize};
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

/// Subject for effective keep-warm policy resolution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSubjectWire {
    pub organization: OrganizationId,
    pub workspace: WorkspaceId,
    pub machine: MachineId,
    pub session: CentralSessionId,
    pub harness: HarnessKind,
}

impl<'de> Deserialize<'de> for KeepWarmSubjectWire {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedSubject {
            organization: OrganizationId,
            workspace: WorkspaceId,
            machine: MachineId,
            session: CentralSessionId,
            harness: HarnessKind,
        }
        let fields: NamedSubject = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            organization: fields.organization,
            workspace: fields.workspace,
            machine: fields.machine,
            session: fields.session,
            harness: fields.harness,
        })
    }
}

/// Keyset cursor for listing keep-warm overrides.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmOverrideKeyWire {
    pub scope: KeepWarmScopeWire,
    pub harness: HarnessKind,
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

/// Resolved effective policy for one session subject.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectiveKeepWarmView {
    pub policy: KeepWarmPolicyWire,
    pub source: KeepWarmSourceWire,
}

impl<'de> Deserialize<'de> for EffectiveKeepWarmView {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedEffective {
            policy: KeepWarmPolicyWire,
            source: KeepWarmSourceWire,
        }
        let fields: NamedEffective = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            policy: fields.policy,
            source: fields.source,
        })
    }
}

/// One D99 keep-warm command submitted to Central over the machine link.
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
        subject: KeepWarmSubjectWire,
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
                subject: KeepWarmSubjectWire,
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
            NamedOperation::ResolveEffective { subject } => Self::ResolveEffective { subject },
        })
    }
}

/// Answered payload for one D99 keep-warm command.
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

/// Closed refusal codes for Central keep-warm operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum KeepWarmRefusalCode {
    WrongOrganization,
    InvalidCadence,
    InvalidPageSize,
    InvalidIdentifier,
    TimeOutOfRange,
}

/// Result of one D99 keep-warm command.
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

/// Correlated RPC marker for D99 prompt-cache keep-warm commands.
pub struct KeepWarmCommandRpc;

impl Rpc for KeepWarmCommandRpc {
    type Target = OrganizationId;
    type Request = KeepWarmOperation;
    type Reply = KeepWarmCommandReply;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmReplyExpectation {
    Set {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
    },
    Clear,
    List {
        max_items: usize,
    },
    ResolveEffective,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum KeepWarmReplyMismatch {
    #[error("keep-warm answer kind did not match the requested operation")]
    WrongAnswerKind,
    #[error("keep-warm set answer did not echo the requested scope and harness")]
    MismatchedOverrideTarget,
    #[error("keep-warm list answer exceeded the requested page limit")]
    PageTooLarge,
    #[error("keep-warm answer carried an out-of-range cadence")]
    InvalidCadence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedKeepWarmReply(KeepWarmCommandReply);

impl CheckedKeepWarmReply {
    #[must_use]
    pub fn into_wire(self) -> KeepWarmCommandReply {
        self.0
    }
}

impl CorrelatedRpc for KeepWarmCommandRpc {
    type ReplyContext = KeepWarmReplyExpectation;
    type CheckedReply = CheckedKeepWarmReply;
    type InvalidReply = KeepWarmReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        match request {
            KeepWarmOperation::Set { scope, harness, .. } => KeepWarmReplyExpectation::Set {
                scope: scope.clone(),
                harness: harness.clone(),
            },
            KeepWarmOperation::Clear { .. } => KeepWarmReplyExpectation::Clear,
            KeepWarmOperation::List { limit, .. } => KeepWarmReplyExpectation::List {
                max_items: usize::from(
                    limit
                        .unwrap_or(KEEP_WARM_DEFAULT_PAGE_SIZE)
                        .min(KEEP_WARM_PAGE_MAX),
                ),
            },
            KeepWarmOperation::ResolveEffective { .. } => {
                KeepWarmReplyExpectation::ResolveEffective
            }
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        match (&context, &reply.result) {
            (_, KeepWarmResult::Refused { .. }) => Ok(CheckedKeepWarmReply(reply)),
            (
                KeepWarmReplyExpectation::Set { scope, harness },
                KeepWarmResult::Answered {
                    answer: KeepWarmAnswer::Set { override_row },
                },
            ) => {
                if &override_row.scope != scope || &override_row.harness != harness {
                    return Err(KeepWarmReplyMismatch::MismatchedOverrideTarget);
                }
                if !override_row.policy.cadence_valid() {
                    return Err(KeepWarmReplyMismatch::InvalidCadence);
                }
                Ok(CheckedKeepWarmReply(reply))
            }
            (
                KeepWarmReplyExpectation::Clear,
                KeepWarmResult::Answered {
                    answer: KeepWarmAnswer::Cleared { .. },
                },
            ) => Ok(CheckedKeepWarmReply(reply)),
            (
                KeepWarmReplyExpectation::List { max_items },
                KeepWarmResult::Answered {
                    answer: KeepWarmAnswer::Listed { overrides, .. },
                },
            ) => {
                if overrides.len() > *max_items {
                    return Err(KeepWarmReplyMismatch::PageTooLarge);
                }
                if overrides.iter().any(|item| !item.policy.cadence_valid()) {
                    return Err(KeepWarmReplyMismatch::InvalidCadence);
                }
                Ok(CheckedKeepWarmReply(reply))
            }
            (
                KeepWarmReplyExpectation::ResolveEffective,
                KeepWarmResult::Answered {
                    answer: KeepWarmAnswer::Effective { effective },
                },
            ) => {
                if !effective.policy.cadence_valid() {
                    return Err(KeepWarmReplyMismatch::InvalidCadence);
                }
                Ok(CheckedKeepWarmReply(reply))
            }
            (
                KeepWarmReplyExpectation::Set { .. }
                | KeepWarmReplyExpectation::Clear
                | KeepWarmReplyExpectation::List { .. }
                | KeepWarmReplyExpectation::ResolveEffective,
                KeepWarmResult::Answered { .. },
            ) => Err(KeepWarmReplyMismatch::WrongAnswerKind),
        }
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked.into_wire()
    }
}

#[cfg(test)]
#[path = "keep_warm_rpc_test.rs"]
mod tests;
