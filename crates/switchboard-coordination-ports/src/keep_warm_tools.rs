#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Public D99 prompt-cache keep-warm tool contracts shared by `/mcp/coordination`,
//! the unified CLI (`agent-collaboration keep-warm ...`), `collaboration-service`,
//! and `switchboard-message-system`.
use std::{future::Future, pin::Pin};

pub use central_link_protocol::keep_warm_rpc::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KEEP_WARM_DEFAULT_PAGE_SIZE,
    KEEP_WARM_EVERY_MINUTES, KEEP_WARM_FOR_HOURS, KEEP_WARM_PAGE_MAX, KeepWarmAnswer,
    KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmOverrideView, KeepWarmPolicyWire,
    KeepWarmRefusalCode, KeepWarmScopeWire, KeepWarmSourceWire, KeepWarmSubjectWire, MachineId,
    OrganizationId, Timestamp, WorkspaceId,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const KEEP_WARM_SET_DESCRIPTION: &str = "Set or update a Central prompt-cache keep-warm override (initiative/D99) for a scope (org, workspace, machine, or session) and harness (claude, codex, cursor). Narrower scopes override broader ones and compiled defaults.";
pub const KEEP_WARM_CLEAR_DESCRIPTION: &str = "Clear a stored Central prompt-cache keep-warm override for a scope and harness, reverting to the next broader override or compiled provider default.";
pub const KEEP_WARM_LIST_DESCRIPTION: &str = "List stored Central prompt-cache keep-warm overrides in deterministic scope and harness order with keyset pagination.";
pub const KEEP_WARM_EFFECTIVE_DESCRIPTION: &str = "Resolve the effective D99 prompt-cache keep-warm policy (session -> machine -> workspace -> org -> compiled default) and its source for a session.";

pub const KEEP_WARM_TOOLS: [(&str, &str); 4] = [
    ("keep_warm_set", KEEP_WARM_SET_DESCRIPTION),
    ("keep_warm_clear", KEEP_WARM_CLEAR_DESCRIPTION),
    ("keep_warm_list", KEEP_WARM_LIST_DESCRIPTION),
    ("keep_warm_effective", KEEP_WARM_EFFECTIVE_DESCRIPTION),
];

pub const KEEP_WARM_CLI_HELP: &str = "\
Manage Central prompt-cache keep-warm overrides (D99)

Usage:
  agent-collaboration keep-warm set --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor> (--every-minutes <1..1440> --for-hours <1..168> | --disabled) [--json]
  agent-collaboration keep-warm clear --scope <org|workspace|machine|session> [--scope-id <ID>] --harness <claude|codex|cursor> [--json]
  agent-collaboration keep-warm list [--limit <1..100>] [--after-scope <SCOPE> --after-scope-id <ID> --after-harness <HARNESS>] [--json]
  agent-collaboration keep-warm effective --workspace-id <WORKSPACE_ID> --session-id <CENTRAL_SESSION_ID> --harness <claude|codex|cursor> [--machine-id <MACHINE_ID>] [--organization-id <ORG_ID>] [--json]
";

/// Scope width argument accepted by MCP and CLI tools.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum KeepWarmScopeKindArg {
    Org,
    Workspace,
    Machine,
    Session,
}

/// Optional scope target before the enrolled Mac fills omitted org/machine defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmScopeTarget {
    Org(Option<OrganizationId>),
    Workspace(WorkspaceId),
    Machine(Option<MachineId>),
    Session(CentralSessionId),
}

/// Tool arguments for `keep_warm_set`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmSetArguments {
    pub scope: KeepWarmScopeKindArg,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    pub harness: HarnessKind,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_hours: Option<u16>,
}

/// Tool arguments for `keep_warm_clear`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmClearArguments {
    pub scope: KeepWarmScopeKindArg,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    pub harness: HarnessKind,
}

/// Tool arguments for `keep_warm_list`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmListArguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_scope: Option<KeepWarmScopeKindArg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_harness: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

/// Tool arguments for `keep_warm_effective`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeepWarmEffectiveArguments {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<OrganizationId>,
    pub workspace_id: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<MachineId>,
    pub session_id: CentralSessionId,
    pub harness: HarnessKind,
}

/// Validated keep-warm request handed to [`KeepWarmCoordinationPort`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmRequest {
    Set {
        scope: KeepWarmScopeTarget,
        harness: HarnessKind,
        policy: KeepWarmPolicyWire,
    },
    Clear {
        scope: KeepWarmScopeTarget,
        harness: HarnessKind,
    },
    List {
        after: Option<KeepWarmOverrideKeyWire>,
        limit: Option<u16>,
    },
    ResolveEffective {
        organization: Option<OrganizationId>,
        workspace: WorkspaceId,
        machine: Option<MachineId>,
        session: CentralSessionId,
        harness: HarnessKind,
    },
}

impl KeepWarmSetArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        let scope = parse_scope_target(self.scope, self.scope_id)?;
        let policy = match (self.enabled, self.every_minutes, self.for_hours) {
            (false, None, None) => KeepWarmPolicyWire::Disabled {},
            (false, _, _) => {
                return Err(KeepWarmToolRefusal::InvalidArguments {
                    detail: "disabled keep-warm policy must omit everyMinutes and forHours"
                        .to_owned(),
                });
            }
            (true, Some(every_minutes), Some(for_hours)) => {
                let policy = KeepWarmPolicyWire::Enabled {
                    every_minutes,
                    for_hours,
                };
                if !policy.cadence_valid() {
                    return Err(KeepWarmToolRefusal::InvalidArguments {
                        detail: "everyMinutes must be 1..=1440 and forHours must be 1..=168"
                            .to_owned(),
                    });
                }
                policy
            }
            (true, _, _) => {
                return Err(KeepWarmToolRefusal::InvalidArguments {
                    detail: "enabled keep-warm policy requires both everyMinutes and forHours"
                        .to_owned(),
                });
            }
        };
        Ok(KeepWarmRequest::Set {
            scope,
            harness: self.harness,
            policy,
        })
    }
}

impl KeepWarmClearArguments {
    pub fn into_request(self) -> Result<KeepWarmRequest, KeepWarmToolRefusal> {
        let scope = parse_scope_target(self.scope, self.scope_id)?;
        Ok(KeepWarmRequest::Clear {
            scope,
            harness: self.harness,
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
        let after = match (self.after_scope, self.after_scope_id, self.after_harness) {
            (None, None, None) => None,
            (Some(scope_kind), Some(scope_id), Some(harness)) => Some(KeepWarmOverrideKeyWire {
                scope: parse_explicit_scope(scope_kind, scope_id)?,
                harness,
            }),
            _ => {
                return Err(KeepWarmToolRefusal::InvalidArguments {
                    detail: "afterScope, afterScopeId, and afterHarness must be provided together"
                        .to_owned(),
                });
            }
        };
        Ok(KeepWarmRequest::List {
            after,
            limit: self.limit,
        })
    }
}

impl KeepWarmEffectiveArguments {
    pub fn into_request(self) -> KeepWarmRequest {
        KeepWarmRequest::ResolveEffective {
            organization: self.organization_id,
            workspace: self.workspace_id,
            machine: self.machine_id,
            session: self.session_id,
            harness: self.harness,
        }
    }
}

fn parse_scope_target(
    kind: KeepWarmScopeKindArg,
    id: Option<String>,
) -> Result<KeepWarmScopeTarget, KeepWarmToolRefusal> {
    match (kind, id) {
        (KeepWarmScopeKindArg::Org, None) => Ok(KeepWarmScopeTarget::Org(None)),
        (KeepWarmScopeKindArg::Org, Some(id)) => OrganizationId::try_from(id)
            .map(|id| KeepWarmScopeTarget::Org(Some(id)))
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid organization scopeId".to_owned(),
            }),
        (KeepWarmScopeKindArg::Machine, None) => Ok(KeepWarmScopeTarget::Machine(None)),
        (KeepWarmScopeKindArg::Machine, Some(id)) => id
            .parse()
            .map(|id| KeepWarmScopeTarget::Machine(Some(id)))
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid machine scopeId".to_owned(),
            }),
        (KeepWarmScopeKindArg::Workspace, Some(id)) => id
            .parse()
            .map(KeepWarmScopeTarget::Workspace)
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid workspace scopeId".to_owned(),
            }),
        (KeepWarmScopeKindArg::Workspace, None) => Err(KeepWarmToolRefusal::InvalidArguments {
            detail: "workspace scope requires scopeId".to_owned(),
        }),
        (KeepWarmScopeKindArg::Session, Some(id)) => CentralSessionId::try_from(id)
            .map(KeepWarmScopeTarget::Session)
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid session scopeId".to_owned(),
            }),
        (KeepWarmScopeKindArg::Session, None) => Err(KeepWarmToolRefusal::InvalidArguments {
            detail: "session scope requires scopeId".to_owned(),
        }),
    }
}

fn parse_explicit_scope(
    kind: KeepWarmScopeKindArg,
    id: String,
) -> Result<KeepWarmScopeWire, KeepWarmToolRefusal> {
    match kind {
        KeepWarmScopeKindArg::Org => OrganizationId::try_from(id)
            .map(|id| KeepWarmScopeWire::Org { id })
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid organization afterScopeId".to_owned(),
            }),
        KeepWarmScopeKindArg::Workspace => id
            .parse()
            .map(|id| KeepWarmScopeWire::Workspace { id })
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid workspace afterScopeId".to_owned(),
            }),
        KeepWarmScopeKindArg::Machine => id
            .parse()
            .map(|id| KeepWarmScopeWire::Machine { id })
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid machine afterScopeId".to_owned(),
            }),
        KeepWarmScopeKindArg::Session => CentralSessionId::try_from(id)
            .map(|id| KeepWarmScopeWire::Session { id })
            .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                detail: "invalid session afterScopeId".to_owned(),
            }),
    }
}

/// Typed outcome wrapper matching the coordination tool convention.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "KeepWarmToolResult_for_{Outcome}")]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmToolResult<Outcome> {
    Returned(Outcome),
    Refused(KeepWarmToolRefusal),
}

impl<Outcome> From<Result<Outcome, KeepWarmToolRefusal>> for KeepWarmToolResult<Outcome> {
    fn from(result: Result<Outcome, KeepWarmToolRefusal>) -> Self {
        match result {
            Ok(outcome) => Self::Returned(outcome),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

/// Closed refusal surface for keep-warm tools.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeepWarmToolRefusal {
    InvalidArguments {
        detail: String,
    },
    NoCentralLink {},
    UnexpectedReply {},
    AnswerLost {},
    TransportUnavailable {},
    CentralRefused {
        code: KeepWarmRefusalCode,
        message: String,
    },
}

pub type KeepWarmOperationFuture<'call, Outcome> =
    Pin<Box<dyn Future<Output = Result<Outcome, KeepWarmToolRefusal>> + Send + 'call>>;

/// Port implemented by the Mac message system's keep-warm coordinator.
pub trait KeepWarmCoordinationPort: Send + Sync {
    fn run<'call>(
        &'call self,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer>;
}

/// Human-readable wording for MCP text content and CLI output.
#[must_use]
pub fn keep_warm_answer_text(result: &KeepWarmToolResult<KeepWarmAnswer>) -> String {
    match result {
        KeepWarmToolResult::Returned(answer) => match answer {
            KeepWarmAnswer::Set { override_row } => format!(
                "Set keep-warm override {} for {} ({}): {}",
                override_row.override_id,
                format_scope(&override_row.scope),
                format_harness(&override_row.harness),
                format_policy(override_row.policy),
            ),
            KeepWarmAnswer::Cleared { cleared: true } => "Cleared keep-warm override.".to_owned(),
            KeepWarmAnswer::Cleared { cleared: false } => {
                "No keep-warm override was stored for that scope and harness.".to_owned()
            }
            KeepWarmAnswer::Listed { overrides, next } => {
                if overrides.is_empty() {
                    return "No keep-warm overrides stored.".to_owned();
                }
                let mut lines: Vec<String> = overrides
                    .iter()
                    .map(|row| {
                        format!(
                            "{} · {} · {} · {}",
                            row.override_id,
                            format_scope(&row.scope),
                            format_harness(&row.harness),
                            format_policy(row.policy),
                        )
                    })
                    .collect();
                if let Some(cursor) = next {
                    lines.push(format!(
                        "More overrides available after {} ({}).",
                        format_scope(&cursor.scope),
                        format_harness(&cursor.harness),
                    ));
                }
                lines.join("\n")
            }
            KeepWarmAnswer::Effective { effective } => format!(
                "Effective keep-warm policy: {} (source: {})",
                format_policy(effective.policy),
                match &effective.source {
                    KeepWarmSourceWire::CompiledDefault {} => "compiled default".to_owned(),
                    KeepWarmSourceWire::Override { scope, override_id } => {
                        format!("override {} on {}", override_id, format_scope(scope))
                    }
                }
            ),
        },
        KeepWarmToolResult::Refused(refusal) => match refusal {
            KeepWarmToolRefusal::InvalidArguments { detail } => {
                format!("Invalid keep-warm arguments: {detail}")
            }
            KeepWarmToolRefusal::NoCentralLink {} => {
                "No active Central machine link is available for keep-warm operations.".to_owned()
            }
            KeepWarmToolRefusal::UnexpectedReply {} => {
                "Central returned an unexpected reply to the keep-warm request.".to_owned()
            }
            KeepWarmToolRefusal::AnswerLost {} => {
                "The keep-warm request left this Mac and its answer was lost.".to_owned()
            }
            KeepWarmToolRefusal::TransportUnavailable {} => {
                "The keep-warm transport is temporarily unavailable.".to_owned()
            }
            KeepWarmToolRefusal::CentralRefused { message, .. } => {
                format!("Central refused keep-warm request: {message}")
            }
        },
    }
}

fn format_scope(scope: &KeepWarmScopeWire) -> String {
    match scope {
        KeepWarmScopeWire::Org { id } => format!("org:{}", id.as_str()),
        KeepWarmScopeWire::Workspace { id } => format!("workspace:{}", id.as_str()),
        KeepWarmScopeWire::Machine { id } => format!("machine:{}", id.as_str()),
        KeepWarmScopeWire::Session { id } => format!("session:{}", id.as_str()),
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
