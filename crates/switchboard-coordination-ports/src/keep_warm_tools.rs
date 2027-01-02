#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public prompt-cache keep-warm tool contracts shared by `/mcp/coordination`,
//! the unified CLI (`agent-collaboration keep-warm ...`), `collaboration-service`,
//! and `switchboard-message-system`.
use std::{future::Future, pin::Pin};

pub use central_link_protocol::keep_warm_rpc::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KEEP_WARM_DEFAULT_PAGE_SIZE,
    KEEP_WARM_EVERY_MINUTES, KEEP_WARM_MAX_PINGS, KEEP_WARM_PAGE_MAX, KeepWarmAnswer,
    KeepWarmCallRequest, KeepWarmModelWire, KeepWarmOperation, KeepWarmOverrideKeyWire,
    KeepWarmOverrideView, KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmScopeWire,
    KeepWarmSourceWire, KeepWarmSubjectView, MachineId, OrganizationId, Timestamp, WorkspaceId,
};
pub use central_tool_port::MessageCallerRefusal;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_ids::{AdmittedLocalSession, SessionId};

#[path = "keep_warm_tool_text.rs"]
mod keep_warm_tool_text;
pub use keep_warm_tool_text::{
    keep_warm_clear_text, keep_warm_effective_text, keep_warm_list_text, keep_warm_set_text,
    keep_warm_toggle_text,
};

pub const KEEP_WARM_SET_DESCRIPTION: &str = "Set or update a Central prompt-cache keep-warm override for a scope (org, workspace, machine, or session), harness (claude, codex, cursor, antigravity) and optionally one model (org, workspace or machine only). Narrower scopes override broader ones, a model override outranks its scope's harness-wide one, and both override compiled defaults.";
pub const KEEP_WARM_CLEAR_DESCRIPTION: &str = "Clear a stored Central prompt-cache keep-warm override for a scope, harness and optional model, reverting to the next override or compiled provider default.";
pub const KEEP_WARM_LIST_DESCRIPTION: &str = "List stored Central prompt-cache keep-warm overrides (harness-wide and model-specific) in deterministic scope, harness and model order with keyset pagination.";
pub const KEEP_WARM_EFFECTIVE_DESCRIPTION: &str = "Resolve the effective prompt-cache keep-warm policy (session -> machine (model) -> machine -> workspace (model) -> workspace -> org (model) -> org -> compiled default, then the session's own toggle) and its source for a registered session, optionally for one model.";
pub const KEEP_WARM_TOGGLE_DESCRIPTION: &str = "Turn prompt-cache keep-warm on or off for the calling session itself. Off pauses the inherited policy without changing it; on restores it. On never enables a policy the owner or the compiled default disabled.";

pub const KEEP_WARM_TOOLS: [(&str, &str); 5] = [
    ("keep_warm_set", KEEP_WARM_SET_DESCRIPTION),
    ("keep_warm_clear", KEEP_WARM_CLEAR_DESCRIPTION),
    ("keep_warm_list", KEEP_WARM_LIST_DESCRIPTION),
    ("keep_warm_effective", KEEP_WARM_EFFECTIVE_DESCRIPTION),
    ("keep_warm_toggle", KEEP_WARM_TOGGLE_DESCRIPTION),
];

/// Tools only the owner's local socket may call. `keep_warm_toggle` is not
/// one: a live session turns its own keep-warm on or off.
pub const KEEP_WARM_OWNER_SOCKET_TOOLS: [&str; 4] = [
    "keep_warm_set",
    "keep_warm_clear",
    "keep_warm_list",
    "keep_warm_effective",
];

pub const KEEP_WARM_CLI_HELP: &str = "\
Manage Central prompt-cache keep-warm overrides and this session's own keep-warm

Usage:
  agent-collaboration keep-warm set --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor|antigravity> [--model <MODEL>] (--every-minutes <1..1440> --max-pings <1..1000> | --disabled) [--json]
  agent-collaboration keep-warm clear --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor|antigravity> [--model <MODEL>] [--json]
  agent-collaboration keep-warm list [--limit <1..100>] [--after-scope <SCOPE> --after-scope-id <ID> --after-harness <HARNESS> [--after-model <MODEL>]] [--json]
  agent-collaboration keep-warm effective --session-id <CENTRAL_SESSION_ID> [--model <MODEL>] [--json]
  agent-collaboration keep-warm toggle <on|off> [--model <MODEL>] [--json]
";

/// The normalized model a caller named, refused when it cannot be one.
pub fn normalize_model_argument(
    raw: Option<String>,
) -> Result<Option<KeepWarmModelWire>, KeepWarmToolRefusal> {
    raw.map(|raw| {
        KeepWarmModelWire::normalize(&raw).map_err(|refusal| {
            KeepWarmToolRefusal::InvalidArguments {
                detail: format!("model: {refusal}"),
            }
        })
    })
    .transpose()
}

/// Scope target accepted by `keep_warm_set` and `keep_warm_clear`.
/// `org` and `machine` default to the enrolled Mac's current organization or machine when `id` is omitted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum KeepWarmScopeInput {
    Org {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<OrganizationId>,
    },
    Workspace {
        id: WorkspaceId,
    },
    Machine {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<MachineId>,
    },
    Session {
        id: CentralSessionId,
    },
}

/// Enabled/disabled keep-warm policy accepted by `keep_warm_set`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmPolicyInput {
    Disabled {},
    Enabled {
        #[schemars(range(min = 1, max = 1440))]
        every_minutes: u16,
        #[schemars(range(min = 1, max = 1000))]
        max_pings: u16,
    },
}

/// Tool arguments for `keep_warm_set`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSetArguments {
    pub caller_session_id: SessionId,
    pub scope: KeepWarmScopeInput,
    pub harness: HarnessKind,
    /// One model the override is specific to, as the harness names it; it is
    /// trimmed and lower-cased. Org, workspace or machine scope only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub policy: KeepWarmPolicyInput,
}

/// Tool arguments for `keep_warm_clear`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmClearArguments {
    pub caller_session_id: SessionId,
    pub scope: KeepWarmScopeInput,
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Tool arguments for `keep_warm_toggle`: turn the calling session's own
/// keep-warm on or off.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmToggleArguments {
    pub caller_session_id: SessionId,
    pub enabled: bool,
    /// The model the session runs, as the harness names it. Omitted, the
    /// Router names the model it last saw the session confirm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Tool arguments for `keep_warm_list`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmListArguments {
    pub caller_session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<KeepWarmOverrideKeyWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u16>,
}

/// Tool arguments for `keep_warm_effective`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmEffectiveArguments {
    pub caller_session_id: SessionId,
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Dedicated success payload for `keep_warm_set`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSetOutput {
    #[serde(rename = "override")]
    pub override_row: KeepWarmOverrideView,
}

/// Dedicated success payload for `keep_warm_clear`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmClearOutput {
    pub cleared: bool,
}

/// Dedicated success payload for `keep_warm_list`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmListOutput {
    pub overrides: Vec<KeepWarmOverrideView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<KeepWarmOverrideKeyWire>,
}

/// Dedicated success payload for `keep_warm_effective`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmEffectiveOutput {
    pub effective: EffectiveKeepWarmView,
}

/// Dedicated success payload for `keep_warm_toggle`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmToggleOutput {
    pub session_id: CentralSessionId,
    pub enabled: bool,
    pub effective: EffectiveKeepWarmView,
}

/// Validated keep-warm request handed to [`KeepWarmCoordinationPort`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmRequest {
    Set {
        scope: KeepWarmScopeInput,
        harness: HarnessKind,
        model: Option<KeepWarmModelWire>,
        policy: KeepWarmPolicyWire,
    },
    Clear {
        scope: KeepWarmScopeInput,
        harness: HarnessKind,
        model: Option<KeepWarmModelWire>,
    },
    List {
        after: Option<KeepWarmOverrideKeyWire>,
        limit: Option<u16>,
    },
    ResolveEffective {
        session_id: SessionId,
        model: Option<KeepWarmModelWire>,
    },
    /// The calling session's own toggle, for the model it runs when known.
    SetSessionToggle {
        enabled: bool,
        model: Option<KeepWarmModelWire>,
    },
}

impl KeepWarmRequest {
    #[must_use]
    pub const fn is_write(&self) -> bool {
        matches!(
            self,
            Self::Set { .. } | Self::Clear { .. } | Self::SetSessionToggle { .. }
        )
    }
}

impl KeepWarmSetArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        let policy = match self.policy {
            KeepWarmPolicyInput::Disabled {} => KeepWarmPolicyWire::Disabled {},
            KeepWarmPolicyInput::Enabled {
                every_minutes,
                max_pings,
            } => {
                let wire = KeepWarmPolicyWire::Enabled {
                    every_minutes,
                    max_pings,
                };
                if !wire.cadence_valid() {
                    return Err(KeepWarmToolRefusal::InvalidArguments {
                        detail: "everyMinutes must be 1..=1440 and maxPings must be 1..=1000"
                            .to_owned(),
                    });
                }
                wire
            }
        };
        let model = normalize_model_argument(self.model)?;
        if model.is_some() && matches!(self.scope, KeepWarmScopeInput::Session { .. }) {
            return Err(model_at_session_scope());
        }
        Ok(KeepWarmRequest::Set {
            scope: self.scope,
            harness: self.harness,
            model,
            policy,
        })
    }
}

fn model_at_session_scope() -> KeepWarmToolRefusal {
    KeepWarmToolRefusal::InvalidArguments {
        detail: "model overrides apply to org, workspace or machine scope, not session".to_owned(),
    }
}

impl KeepWarmClearArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        let model = normalize_model_argument(self.model)?;
        if model.is_some() && matches!(self.scope, KeepWarmScopeInput::Session { .. }) {
            return Err(model_at_session_scope());
        }
        Ok(KeepWarmRequest::Clear {
            scope: self.scope,
            harness: self.harness,
            model,
        })
    }
}

impl KeepWarmToggleArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        Ok(KeepWarmRequest::SetSessionToggle {
            enabled: self.enabled,
            model: normalize_model_argument(self.model)?,
        })
    }
}

impl KeepWarmListArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        if let Some(limit) = self.limit
            && !(1..=KEEP_WARM_PAGE_MAX).contains(&limit)
        {
            return Err(KeepWarmToolRefusal::InvalidArguments {
                detail: format!("limit must be between 1 and {KEEP_WARM_PAGE_MAX}"),
            });
        }
        Ok(KeepWarmRequest::List {
            after: self.after,
            limit: self.limit,
        })
    }
}

impl KeepWarmEffectiveArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        Ok(KeepWarmRequest::ResolveEffective {
            session_id: self.session_id,
            model: normalize_model_argument(self.model)?,
        })
    }
}

/// Refusal returned by keep-warm coordination tools and CLI subcommands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmToolRefusal {
    OwnerSocketRequired {},
    Caller {
        reason: MessageCallerRefusal,
    },
    InvalidArguments {
        detail: String,
    },
    NoCentralLink {},
    SessionProofRequired {},
    AnswerLost {
        operation_may_have_committed: bool,
    },
    CentralBusy {},
    WaitLineDeadline {},
    LinkChanged {},
    RunRetired {},
    TransportUnavailable {},
    UnexpectedReply {},
    CentralRefused {
        code: KeepWarmRefusalCode,
        message: String,
    },
}

/// Typed tool output returned by every keep-warm MCP tool and SDK method.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum KeepWarmToolResult<T> {
    Returned(T),
    Refused(KeepWarmToolRefusal),
}

impl<T> From<Result<T, KeepWarmToolRefusal>> for KeepWarmToolResult<T> {
    fn from(value: Result<T, KeepWarmToolRefusal>) -> Self {
        match value {
            Ok(returned) => Self::Returned(returned),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

pub type KeepWarmOperationFuture<'call, T> =
    Pin<Box<dyn Future<Output = Result<T, KeepWarmToolRefusal>> + Send + 'call>>;

/// Port connecting `collaboration-service` to the enrolled Mac's Central keep-warm RPC.
pub trait KeepWarmCoordinationPort: Send + Sync {
    fn check_available(&self) -> Result<(), KeepWarmToolRefusal> {
        Ok(())
    }

    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer>;
}

#[cfg(test)]
#[path = "keep_warm_tools_test.rs"]
mod tests;
