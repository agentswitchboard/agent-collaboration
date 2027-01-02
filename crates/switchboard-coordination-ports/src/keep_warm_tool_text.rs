//! Human-readable text for every keep-warm tool result, shared by the MCP
//! tools and `agent-collaboration keep-warm`.
use super::{
    EffectiveKeepWarmView, HarnessKind, KeepWarmClearOutput, KeepWarmEffectiveOutput,
    KeepWarmListOutput, KeepWarmModelWire, KeepWarmPolicyWire, KeepWarmScopeWire,
    KeepWarmSetOutput, KeepWarmSourceWire, KeepWarmToggleOutput, KeepWarmToolRefusal,
    KeepWarmToolResult,
};

/// Human-readable formatting for `keep_warm_set` output.
#[must_use]
pub fn keep_warm_set_text(result: &KeepWarmToolResult<KeepWarmSetOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) => format!(
            "Keep-warm override saved: {} {}{} -> {} (id {})",
            format_scope(&out.override_row.scope),
            format_harness(&out.override_row.harness),
            format_model(out.override_row.model.as_ref()),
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
            "No keep-warm override was stored for that scope, harness and model.".to_owned()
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
                    "- {} {}{} -> {} (id {})",
                    format_scope(&row.scope),
                    format_harness(&row.harness),
                    format_model(row.model.as_ref()),
                    format_policy(row.policy),
                    row.override_id
                ));
            }
            if let Some(cursor) = &out.next {
                lines.push(format!(
                    "Next cursor: {} {}{}",
                    format_scope(&cursor.scope),
                    format_harness(&cursor.harness),
                    format_model(cursor.model.as_ref())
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
            format!(
                "Effective keep-warm policy: {}",
                format_effective(&out.effective)
            )
        }
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

/// Human-readable formatting for `keep_warm_toggle` output.
#[must_use]
pub fn keep_warm_toggle_text(result: &KeepWarmToolResult<KeepWarmToggleOutput>) -> String {
    match result {
        KeepWarmToolResult::Returned(out) => format!(
            "Keep-warm turned {} for this session. Effective policy: {}",
            if out.enabled { "on" } else { "off" },
            format_effective(&out.effective)
        ),
        KeepWarmToolResult::Refused(refusal) => format_refusal(refusal),
    }
}

fn format_effective(effective: &EffectiveKeepWarmView) -> String {
    let source = match &effective.source {
        KeepWarmSourceWire::CompiledDefault {} => "compiled default".to_owned(),
        KeepWarmSourceWire::Override {
            scope,
            override_id,
            model,
        } => format!(
            "override {}{} (id {override_id})",
            format_scope(scope),
            format_model(model.as_ref())
        ),
        KeepWarmSourceWire::LegacyToggleOff {
            inherited_every_minutes,
            inherited_for_hours,
        } => format!(
            "this session turned keep-warm off; on restores every {inherited_every_minutes}m for {inherited_for_hours}h"
        ),
        KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes,
            inherited_max_pings,
        } => format!(
            "this session turned keep-warm off; on restores every {inherited_every_minutes}m up to {inherited_max_pings} pings"
        ),
    };
    format!("{} (source: {source})", format_policy(effective.policy))
}

fn format_refusal(refusal: &KeepWarmToolRefusal) -> String {
    match refusal {
        KeepWarmToolRefusal::OwnerSocketRequired {} => {
            "Keep-warm operations are only accepted over the local owner-only control socket."
                .to_owned()
        }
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
        } => "Keep-warm write timed out or lost its reply; the change may have committed on Central. Inspect with keep-warm list or effective before retrying.".to_owned(),
        KeepWarmToolRefusal::AnswerLost {
            operation_may_have_committed: false,
        } => "Keep-warm read lost its reply before settling.".to_owned(),
        KeepWarmToolRefusal::WaitLineDeadline {} => "The queue wait timed out. Nothing was sent. Try again.".to_owned(),
            KeepWarmToolRefusal::LinkChanged {} => "The Central link changed. Nothing was sent. Retry on the current link.".to_owned(),
            KeepWarmToolRefusal::RunRetired {} => "This Router run has retired. Nothing was sent.".to_owned(),
            KeepWarmToolRefusal::CentralBusy {} => {
            "Central is busy. Nothing was sent. Try again.".to_owned()
        }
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
        HarnessKind::Antigravity => "antigravity",
    }
}

fn format_model(model: Option<&KeepWarmModelWire>) -> String {
    model.map_or_else(String::new, |model| format!(" model:{model}"))
}

fn format_policy(policy: KeepWarmPolicyWire) -> String {
    match policy {
        KeepWarmPolicyWire::LegacyEnabled {
            every_minutes,
            for_hours,
        } => format!("enabled (every {every_minutes}m for {for_hours}h)"),
        KeepWarmPolicyWire::Disabled {} => "disabled".to_owned(),
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            max_pings,
        } => format!("enabled (every {every_minutes}m up to {max_pings} pings)"),
    }
}
