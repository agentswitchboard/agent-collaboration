#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public prompt-cache keep-warm tool contracts shared by `/mcp/coordination`,
//! the unified CLI (`agent-collaboration keep-warm ...`), `collaboration-service`,
//! and `switchboard-message-system`.
use std::{future::Future, pin::Pin};

pub use central_link_protocol::keep_warm_rpc::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KEEP_WARM_DEFAULT_PAGE_SIZE,
    KEEP_WARM_EVERY_MINUTES, KEEP_WARM_FOR_HOURS, KEEP_WARM_PAGE_MAX, KeepWarmAnswer,
    KeepWarmCallRequest, KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmOverrideView,
    KeepWarmPolicyWire, KeepWarmRefusalCode, KeepWarmScopeWire, KeepWarmSourceWire, MachineId,
    OrganizationId, Timestamp, WorkspaceId,
};
pub use central_tool_port::MessageCallerRefusal;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use workspace_ids::{AdmittedLocalSession, SessionId};

pub const KEEP_WARM_SET_DESCRIPTION: &str = "Set or update a Central prompt-cache keep-warm override for a scope (org, workspace, machine, or session) and harness (claude, codex, cursor). Narrower scopes override broader ones and compiled defaults.";
pub const KEEP_WARM_CLEAR_DESCRIPTION: &str = "Clear a stored Central prompt-cache keep-warm override for a scope and harness, reverting to the next broader override or compiled provider default.";
pub const KEEP_WARM_LIST_DESCRIPTION: &str = "List stored Central prompt-cache keep-warm overrides in deterministic scope and harness order with keyset pagination.";
pub const KEEP_WARM_EFFECTIVE_DESCRIPTION: &str = "Resolve the effective prompt-cache keep-warm policy (session -> machine -> workspace -> org -> compiled default) and its source for a registered session.";

pub const KEEP_WARM_TOOLS: [(&str, &str); 4] = [
    ("keep_warm_set", KEEP_WARM_SET_DESCRIPTION),
    ("keep_warm_clear", KEEP_WARM_CLEAR_DESCRIPTION),
    ("keep_warm_list", KEEP_WARM_LIST_DESCRIPTION),
    ("keep_warm_effective", KEEP_WARM_EFFECTIVE_DESCRIPTION),
];

pub const KEEP_WARM_CLI_HELP: &str = "\
Manage Central prompt-cache keep-warm overrides

Usage:
  agent-collaboration keep-warm set --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor> (--every-minutes <1..1440> --for-hours <1..168> | --disabled) [--json]
  agent-collaboration keep-warm clear --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor> [--json]
  agent-collaboration keep-warm list [--limit <1..100>] [--after-scope <SCOPE> --after-scope-id <ID> --after-harness <HARNESS>] [--json]
  agent-collaboration keep-warm effective --session-id <CENTRAL_SESSION_ID> [--json]
";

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
        #[schemars(range(min = 1, max = 168))]
        for_hours: u16,
    },
}

/// Tool arguments for `keep_warm_set`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSetArguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_session_id: Option<SessionId>,
    pub scope: KeepWarmScopeInput,
    pub harness: HarnessKind,
    pub policy: KeepWarmPolicyInput,
}

/// Tool arguments for `keep_warm_clear`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmClearArguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_session_id: Option<SessionId>,
    pub scope: KeepWarmScopeInput,
    pub harness: HarnessKind,
}

/// Tool arguments for `keep_warm_list`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmListArguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_session_id: Option<SessionId>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_session_id: Option<SessionId>,
    pub session_id: CentralSessionId,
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

/// Validated keep-warm request handed to [`KeepWarmCoordinationPort`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmRequest {
    Set {
        scope: KeepWarmScopeInput,
        harness: HarnessKind,
        policy: KeepWarmPolicyWire,
    },
    Clear {
        scope: KeepWarmScopeInput,
        harness: HarnessKind,
    },
    List {
        after: Option<KeepWarmOverrideKeyWire>,
        limit: Option<u16>,
    },
    ResolveEffective {
        session_id: CentralSessionId,
    },
}

impl KeepWarmRequest {
    #[must_use]
    pub const fn is_write(&self) -> bool {
        matches!(self, Self::Set { .. } | Self::Clear { .. })
    }
}

impl KeepWarmSetArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        let policy = match self.policy {
            KeepWarmPolicyInput::Disabled {} => KeepWarmPolicyWire::Disabled {},
            KeepWarmPolicyInput::Enabled {
                every_minutes,
                for_hours,
            } => {
                let wire = KeepWarmPolicyWire::Enabled {
                    every_minutes,
                    for_hours,
                };
                if !wire.cadence_valid() {
                    return Err(KeepWarmToolRefusal::InvalidArguments {
                        detail: "everyMinutes must be 1..=1440 and forHours must be 1..=168"
                            .to_owned(),
                    });
                }
                wire
            }
        };
        Ok(KeepWarmRequest::Set {
            scope: self.scope,
            harness: self.harness,
            policy,
        })
    }
}

impl KeepWarmClearArguments {
    #[must_use]
    pub fn into_request(self) -> KeepWarmRequest {
        KeepWarmRequest::Clear {
            scope: self.scope,
            harness: self.harness,
        }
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
    #[must_use]
    pub fn into_request(self) -> KeepWarmRequest {
        KeepWarmRequest::ResolveEffective {
            session_id: self.session_id,
        }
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

/// Human-readable formatting for `keep_warm_set` output.
#[must_use]
pub fn keep_warm_set_text(result: &KeepWarmToolResult<KeepWarmSetOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) => format!(
            "Keep-warm override saved: {} {} -> {} (id {})",
            format_scope(&out.override_row.scope),
            format_harness(&out.override_row.harness),
            format_policy(out.override_row.policy),
            out.override_row.override_id
        ),
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

/// Human-readable formatting for `keep_warm_clear` output.
#[must_use]
pub fn keep_warm_clear_text(result: &KeepWarmToolResult<KeepWarmClearOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) if out.cleared => {
            "Keep-warm override cleared.".to_owned()
        }
        KeepWarmToolResult::Returned(_) => {
            "No keep-warm override was stored for that scope and harness.".to_owned()
        }
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

/// Human-readable formatting for `keep_warm_list` output.
#[must_use]
pub fn keep_warm_list_text(result: &KeepWarmToolResult<KeepWarmListOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) => {
            if out.overrides.is_empty() {
                return "No Central keep-warm overrides are stored.".to_owned();
            }
            let mut lines = Vec::with_capacity(out.overrides.len() + 1);
            for row in &out.overrides {
                lines.push(format!(
                    "- {} {} -> {} (id {})",
                    format_scope(&row.scope),
                    format_harness(&row.harness),
                    format_policy(row.policy),
                    row.override_id
                ));
            }
            if let Some(cursor) = &out.next {
                lines.push(format!(
                    "Next cursor: {} {}",
                    format_scope(&cursor.scope),
                    format_harness(&cursor.harness)
                ));
            }
            lines.join("\n")
        }
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

/// Human-readable formatting for `keep_warm_effective` output.
#[must_use]
pub fn keep_warm_effective_text(result: &KeepWarmToolResult<KeepWarmEffectiveOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) => {
            let source = match &out.effective.source {
                KeepWarmSourceWire::CompiledDefault {} => "compiled default".to_owned(),
                KeepWarmSourceWire::Override { scope, override_id } => {
                    format!("override {} (id {override_id})", format_scope(scope))
                }
            };
            format!(
                "Effective keep-warm policy: {} (source: {source})",
                format_policy(out.effective.policy)
            )
        }
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

fn format_refusal(refusal: &KeepWarmToolRefusal) -> String {
    match refusal {
        KeepWarmToolRefusal::Caller { reason } => format!("Keep-warm caller refused: {reason:?}"),
        KeepWarmToolRefusal::InvalidArguments { detail } => {
            format!("Invalid keep-warm arguments: {detail}")
        }
        KeepWarmToolRefusal::NoCentralLink {} => {
            "Keep-warm is unavailable without an enrolled Central machine link.".to_owned()
        }
        KeepWarmToolRefusal::SessionProofRequired {} => {
            "Keep-warm is unavailable without a live registered Central session proof.".to_owned()
        }
        KeepWarmToolRefusal::AnswerLost {
            operation_may_have_committed: true,
        } => "Keep-warm write timed out or lost its reply; the change may have committed on Central. Inspect with keep-warm list before retrying.".to_owned(),
        KeepWarmToolRefusal::AnswerLost {
            operation_may_have_committed: false,
        } => "Keep-warm read lost its reply before settling.".to_owned(),
        KeepWarmToolRefusal::TransportUnavailable {} => {
            "Keep-warm request could not reach Central.".to_owned()
        }
        KeepWarmToolRefusal::UnexpectedReply {} => {
            "Central returned an unexpected keep-warm reply.".to_owned()
        }
        KeepWarmToolRefusal::CentralRefused { code, message } => {
            format!("Central refused keep-warm request ({code:?}): {message}")
        }
    }
}

fn format_scope(scope: &KeepWarmScopeWire) -> String {
    match scope {
        KeepWarmScopeWire::Org { id } => format!("org:{}", id.as_str()),
        KeepWarmScopeWire::Workspace { id } => format!("workspace:{id}"),
        KeepWarmScopeWire::Machine { id } => format!("machine:{id}"),
        KeepWarmScopeWire::Session { id } => format!("session:{id}"),
    }
}

fn format_harness(harness: &HarnessKind) -> &'static str {
    match harness {
        HarnessKind::Claude => "claude",
        HarnessKind::Codex => "codex",
        HarnessKind::Cursor => "cursor",
    }
}

fn format_policy(policy: KeepWarmPolicyWire) -> String {
    match policy {
        KeepWarmPolicyWire::Disabled {} => "disabled".to_owned(),
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            for_hours,
        } => format!("enabled (every {every_minutes}m for {for_hours}h)"),
    }
}

#[cfg(test)]
#[path = "keep_warm_tools_test.rs"]
mod tests;
