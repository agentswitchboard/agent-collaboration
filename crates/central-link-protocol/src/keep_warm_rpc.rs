#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Prompt-cache keep-warm RPC on the authenticated organization machine link.
//!
//! Central owns the compiled provider defaults, sparse harness-wide and
//! model-specific overrides, and each session's own on/off toggle. External
//! callers prove their live session identity (`KeepWarmCallRequest::Session`),
//! while enrolled Mac runtimes perform read-only effective lookups for sessions
//! registered on their own machine (`KeepWarmCallRequest::ResolveForRegisteredSession`).
pub use fleet_identity_protocol::{HarnessKind, OrganizationId, SessionSecret};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::{self, Debug};
pub use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};
pub use workspace_model::Timestamp;

#[path = "keep_warm_rpc_model.rs"]
mod model;
#[path = "keep_warm_rpc_reply.rs"]
mod reply;

pub use model::{KEEP_WARM_MODEL_MAX_CHARS, KeepWarmModelWire, KeepWarmModelWireRefusal};
pub use reply::{KeepWarmCommandRpc, KeepWarmReplyContext, KeepWarmReplyMismatch};

/// Maximum overrides returned in one listed page (matches `fleet_wakes::KEEP_WARM_PAGE_MAX`).
pub const KEEP_WARM_PAGE_MAX: u16 = 100;
/// Default page size when `limit` is omitted on `List`.
pub const KEEP_WARM_DEFAULT_PAGE_SIZE: u16 = 50;
/// Allowed cadence range for warming interval (minutes).
pub const KEEP_WARM_EVERY_MINUTES: std::ops::RangeInclusive<u16> = 1..=1_440;
/// Allowed number of warm prompts per idle period.
pub const KEEP_WARM_MAX_PINGS: std::ops::RangeInclusive<u16> = 1..=1000;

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
    Enabled {
        every_minutes: u16,
        max_pings: u16,
    },
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    LegacyEnabled {
        every_minutes: u16,
        for_hours: u16,
    },
}

impl KeepWarmPolicyWire {
    #[must_use]
    pub fn cadence_valid(self) -> bool {
        match self {
            Self::Disabled {} => true,
            Self::LegacyEnabled {
                every_minutes,
                for_hours,
            } => KEEP_WARM_EVERY_MINUTES.contains(&every_minutes) && (1..=168).contains(&for_hours),
            Self::Enabled {
                every_minutes,
                max_pings,
            } => {
                KEEP_WARM_EVERY_MINUTES.contains(&every_minutes)
                    && KEEP_WARM_MAX_PINGS.contains(&max_pings)
            }
        }
    }
}

fn present_budget<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u16>, D::Error> {
    u16::deserialize(input).map(Some)
}

fn legacy_count<E: serde::de::Error>(minutes: u16, hours: u16) -> Result<u16, E> {
    if !KEEP_WARM_EVERY_MINUTES.contains(&minutes) || !(1..=168).contains(&hours) {
        return Err(E::custom("invalid legacy keep-warm cadence"));
    }
    Ok(((hours * 60 - 1) / minutes).clamp(1, 1000))
}

fn read_policy<'de, D: Deserializer<'de>>(input: D) -> Result<KeepWarmPolicyWire, D::Error> {
    #[derive(Deserialize)]
    #[serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    enum NamedPolicy {
        Disabled {},
        Enabled {
            every_minutes: u16,
            #[serde(default, deserialize_with = "present_budget")]
            max_pings: Option<u16>,
            #[serde(default, deserialize_with = "present_budget")]
            for_hours: Option<u16>,
        },
    }
    match crate::link_typed_calls::named_map(input)? {
        NamedPolicy::Disabled {} => Ok(KeepWarmPolicyWire::Disabled {}),
        NamedPolicy::Enabled {
            every_minutes,
            max_pings: Some(max_pings),
            for_hours: None,
        } => Ok(KeepWarmPolicyWire::Enabled {
            every_minutes,
            max_pings,
        }),
        NamedPolicy::Enabled {
            every_minutes,
            max_pings: None,
            for_hours: Some(for_hours),
        } => {
            legacy_count::<D::Error>(every_minutes, for_hours)?;
            Ok(KeepWarmPolicyWire::LegacyEnabled {
                every_minutes,
                for_hours,
            })
        }
        NamedPolicy::Enabled { .. } => Err(serde::de::Error::custom(
            "expected exactly one of maxPings and forHours",
        )),
    }
}

impl<'de> Deserialize<'de> for KeepWarmPolicyWire {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        match read_policy(input)? {
            Self::LegacyEnabled {
                every_minutes,
                for_hours,
            } => Ok(Self::Enabled {
                every_minutes,
                max_pings: legacy_count(every_minutes, for_hours)?,
            }),
            policy @ (Self::Disabled {} | Self::Enabled { .. }) => Ok(policy),
        }
    }
}

/// Keyset cursor for deterministic `List` pagination: scope, harness, then
/// model, a harness-wide override (no model) before its model-specific ones.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmOverrideKeyWire {
    pub scope: KeepWarmScopeWire,
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<KeepWarmModelWire>,
}

impl KeepWarmOverrideKeyWire {
    fn sort_key(&self) -> (&'static str, &str, &'static str, &str) {
        let (kind, scope_id) = self.scope.sort_key();
        (
            kind,
            scope_id,
            harness_wire_str(&self.harness),
            self.model.as_ref().map_or("", KeepWarmModelWire::as_str),
        )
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
            #[serde(default)]
            model: Option<KeepWarmModelWire>,
        }
        let fields: NamedKey = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            scope: fields.scope,
            harness: fields.harness,
            model: fields.model,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<KeepWarmModelWire>,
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
            model: self.model.clone(),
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
            #[serde(default)]
            model: Option<KeepWarmModelWire>,
            policy: KeepWarmPolicyWire,
            created_at: Timestamp,
            updated_at: Timestamp,
        }
        let fields: NamedView = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            override_id: fields.override_id,
            scope: fields.scope,
            harness: fields.harness,
            model: fields.model,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
    },
    /// The session turned itself off; the inherited cadence is what turning
    /// it back on restores.
    SessionToggleOff {
        inherited_every_minutes: u16,
        inherited_max_pings: u16,
    },
    #[serde(rename = "sessionToggleOff")]
    #[schemars(skip)]
    LegacyToggleOff {
        inherited_every_minutes: u16,
        inherited_for_hours: u16,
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
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
            },
            SessionToggleOff {
                inherited_every_minutes: u16,
                #[serde(default, deserialize_with = "present_budget")]
                inherited_max_pings: Option<u16>,
                #[serde(default, deserialize_with = "present_budget")]
                inherited_for_hours: Option<u16>,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedSource::CompiledDefault {} => Self::CompiledDefault {},
            NamedSource::Override {
                scope,
                override_id,
                model,
            } => Self::Override {
                scope,
                override_id,
                model,
            },
            NamedSource::SessionToggleOff {
                inherited_every_minutes,
                inherited_max_pings,
                inherited_for_hours,
            } => Self::SessionToggleOff {
                inherited_every_minutes,
                inherited_max_pings: match (inherited_max_pings, inherited_for_hours) {
                    (Some(pings), None) => pings,
                    (None, Some(hours)) => legacy_count(inherited_every_minutes, hours)?,
                    _ => {
                        return Err(serde::de::Error::custom(
                            "expected exactly one inherited budget",
                        ));
                    }
                },
            },
        })
    }
}

/// Authoritative subject tuple for which Central resolved an effective
/// keep-warm policy, with the model the lookup named, if any.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSubjectView {
    pub organization_id: OrganizationId,
    pub workspace_id: WorkspaceId,
    pub machine_id: MachineId,
    pub session_id: CentralSessionId,
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<KeepWarmModelWire>,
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
            #[serde(default)]
            model: Option<KeepWarmModelWire>,
        }
        let fields: NamedSubject = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            organization_id: fields.organization_id,
            workspace_id: fields.workspace_id,
            machine_id: fields.machine_id,
            session_id: fields.session_id,
            harness: fields.harness,
            model: fields.model,
        })
    }
}

/// Resolved effective policy for one registered session, and the session's
/// own toggle (on when it never turned itself off).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EffectiveKeepWarmView {
    pub subject: KeepWarmSubjectView,
    pub policy: KeepWarmPolicyWire,
    pub source: KeepWarmSourceWire,
    pub session_toggle_enabled: bool,
}

impl<'de> Deserialize<'de> for EffectiveKeepWarmView {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct NamedEffective {
            subject: KeepWarmSubjectView,
            policy: KeepWarmPolicyWire,
            source: KeepWarmSourceWire,
            session_toggle_enabled: bool,
        }
        let fields: NamedEffective = crate::link_typed_calls::named_map(input)?;
        Ok(Self {
            subject: fields.subject,
            policy: fields.policy,
            source: fields.source,
            session_toggle_enabled: fields.session_toggle_enabled,
        })
    }
}

/// One keep-warm operation requested by an authenticated live session.
/// `SetSessionToggle` applies to the calling session itself.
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
        policy: KeepWarmPolicyWire,
    },
    Clear {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<KeepWarmOverrideKeyWire>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u16>,
    },
    ResolveEffective {
        session_id: CentralSessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
    },
    /// The caller's own toggle. `model` is the model the session runs, so the
    /// answer reports the same policy the Mac's own lookup resolves.
    SetSessionToggle {
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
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
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
                #[serde(deserialize_with = "read_policy")]
                policy: KeepWarmPolicyWire,
            },
            Clear {
                scope: KeepWarmScopeWire,
                harness: HarnessKind,
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
            },
            List {
                #[serde(default)]
                after: Option<KeepWarmOverrideKeyWire>,
                #[serde(default)]
                limit: Option<u16>,
            },
            ResolveEffective {
                session_id: CentralSessionId,
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
            },
            SetSessionToggle {
                enabled: bool,
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedOperation::Set {
                scope,
                harness,
                model,
                policy,
            } => Self::Set {
                scope,
                harness,
                model,
                policy,
            },
            NamedOperation::Clear {
                scope,
                harness,
                model,
            } => Self::Clear {
                scope,
                harness,
                model,
            },
            NamedOperation::List { after, limit } => Self::List { after, limit },
            NamedOperation::ResolveEffective { session_id, model } => {
                Self::ResolveEffective { session_id, model }
            }
            NamedOperation::SetSessionToggle { enabled, model } => {
                Self::SetSessionToggle { enabled, model }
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
    /// this enrolled machine, naming the model the session runs when the Mac knows it.
    /// Never authorizes mutations or list queries.
    ResolveForRegisteredSession {
        session_id: CentralSessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<KeepWarmModelWire>,
    },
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
            Self::ResolveForRegisteredSession { session_id, model } => formatter
                .debug_struct("KeepWarmCallRequest::ResolveForRegisteredSession")
                .field("session_id", session_id)
                .field("model", model)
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
                #[serde(default)]
                model: Option<KeepWarmModelWire>,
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
            NamedCall::ResolveForRegisteredSession { session_id, model } => {
                Self::ResolveForRegisteredSession { session_id, model }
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
    /// The calling session's toggle as now stored, and what it now resolves to.
    SessionToggle {
        session_id: CentralSessionId,
        enabled: bool,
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
            SessionToggle {
                session_id: CentralSessionId,
                enabled: bool,
                effective: EffectiveKeepWarmView,
            },
        }
        Ok(match crate::link_typed_calls::named_map(input)? {
            NamedAnswer::Set { override_row } => Self::Set { override_row },
            NamedAnswer::Cleared { cleared } => Self::Cleared { cleared },
            NamedAnswer::Listed { overrides, next } => Self::Listed { overrides, next },
            NamedAnswer::Effective { effective } => Self::Effective { effective },
            NamedAnswer::SessionToggle {
                session_id,
                enabled,
                effective,
            } => Self::SessionToggle {
                session_id,
                enabled,
                effective,
            },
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
    /// A model-specific override was asked for at a session scope.
    InvalidModel,
}

/// Result of one keep-warm command.
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::large_enum_variant,
        reason = "one result is built, checked and sent once per call; the refusal is a small marker of this wire shape"
    )
)]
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
        #[cfg_attr(
            not(target_arch = "wasm32"),
            expect(
                clippy::large_enum_variant,
                reason = "the decoder mirror of the wire result, built once per reply"
            )
        )]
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

#[cfg(test)]
#[path = "keep_warm_rpc_test.rs"]
mod tests;
