//! Antigravity (`agy acp`) on the standard ACP surface (D83, D84, D87).
//!
//! What it offers beyond the standard, as observed on `agy` 1.5.18–1.5.20
//! (e-antigravity-real-session.md):
//! - Steering is a second `session/prompt` during the running turn: the agent
//!   folds it in and settles the first prompt RPC at once while its tool
//!   runs on. It rejects the Router's `_session/steering` (`-32601`) and
//!   advertises no `_meta.steering`.
//! - Its modes are `default` (asks before edits and commands), `accept-edits`,
//!   `auto` (approves edits and safe commands, asks before irreversible
//!   actions) and `plan`. Run-everything is a launch flag the Router never
//!   passes.
//! - `compact` is one of its slash commands. Its command rows carry only a
//!   name and a description, so which of them are skills is not established.
//! - Model and thinking level are standard `configOptions` (`model`,
//!   `thought_level`); no vendor metadata describes them.

use acp_client_runtime::{
    LostSession, NoAnswerCarrier, PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts,
    ProviderUpdate, RouterMcpToolCallCandidate, RouterMcpToolCallKind, SteerWire,
    UnansweredAskKind,
};
use serde_json::Value;
use session_event_model::{PromptContent, ProviderSubmission, SkillSourceError, SkillView};

pub struct AntigravityAcpBehavior;

impl ProviderBehavior for AntigravityAcpBehavior {
    /// UW-25. A silent load can stall even on a warm worker.
    fn silent_restore_retry(&self) -> Option<acp_client_runtime::SilentRestoreRetry> {
        Some(acp_client_runtime::SilentRestoreRetry {
            first_attempt_timeout: std::time::Duration::from_secs(10),
            exhausted_message: Some(
                "Antigravity didn't answer for this chat. Other chats keep working. The chat isn't damaged; it opens again when Antigravity is started fresh on this Mac.",
            ),
        })
    }

    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        // It runs on the Mac's existing Antigravity sign-in (D75 is later).
        acp_client_runtime::ProviderInitializationAuthentication::NotRequested
    }

    fn can_reuse_setting_confirmation(
        &self,
        _kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        false
    }

    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        acp_client_runtime::ModelMetadataSource::Unavailable
    }

    fn decode_model_metadata(
        &self,
        _value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        provider_session_machines::ModelReasoningMetadata::Unknown(
            provider_session_machines::ModelReasoningUnknown::UnsupportedSource,
        )
    }

    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        // Its own `auto` realizes Router auto; `default` asks first. How its
        // auto treats actions outside the grant is its own classifier's call
        // and has not been observed, so it is reported unknown.
        acp_client_runtime::AutoPermissionMode {
            realized_by: Some("auto"),
            fallback: Some("default"),
            realization: acp_client_runtime::AutoRealization::Unknown,
            stand_in_reason: None,
        }
    }

    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        let offered_commands = crate::offered_commands::offered_commands(&update, |_| true);
        let skill_view = match update {
            ProviderUpdate::SessionAdmitted | ProviderUpdate::Commands { .. } => Some(
                SkillView::Unavailable(SkillSourceError::UnestablishedClassification),
            ),
            ProviderUpdate::SessionClosed => Some(SkillView::Unknown),
            ProviderUpdate::ToolStatus { .. } => None,
        };
        Ok(ProviderFacts {
            offered_commands,
            skill_view,
            compaction: None,
        })
    }

    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        // Slash commands pass through as the person typed them; a selected
        // skill needs a classification Antigravity does not give.
        if !submission.selected.is_empty() {
            return Err(ProviderError::SourceUnavailable);
        }
        Ok(submission.content)
    }

    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        Ok(PreparedCompact::Prompt(vec![
            PromptContent::text("/compact".into()).map_err(|_| ProviderError::Unsupported)?,
        ]))
    }

    fn steer_wire(&self) -> SteerWire {
        SteerWire::ConcurrentPrompt
    }

    /// agy 1.6.4 refuses a prompt while one of its asks is open, with JSON-RPC's
    /// internal error and this sentence (UW-23). Any other wording stays unknown,
    /// so a changed one can cost a message but never send it twice.
    fn steer_error_means_waiting_for_answer(&self, code: i32, message: &str) -> bool {
        code == -32_603
            && message.contains("Can't add this prompt")
            && message.contains("is waiting for a permission or question answer")
    }

    /// With one process for each session, agy 1.6.7 answers so when a session's own process
    /// has ended: the turn that ran, and then every later prompt. The front process and the
    /// other sessions go on.
    fn prompt_error_means_session_lost(&self, code: i32, message: &str) -> Option<LostSession> {
        match code {
            -32_002 if message.starts_with("Session not found") => {
                Some(LostSession::BeforeThePrompt)
            }
            -32_603 if message.contains("process serving this session exited") => {
                Some(LostSession::DuringTheTurn)
            }
            _ => None,
        }
    }

    /// agy 1.5.20 compiles tool schema patterns with Go's RE2
    /// (docs/upstream-workarounds/uw-20-antigravity-re2-tool-schema-patterns.md).
    fn mcp_tool_schema_patterns(&self) -> acp_client_runtime::McpToolSchemaPatterns {
        acp_client_runtime::McpToolSchemaPatterns::Re2
    }

    fn matches_router_mcp_tool_call(
        &self,
        candidate: RouterMcpToolCallCandidate<'_>,
        server: &str,
        tool: &str,
    ) -> bool {
        // agy 1.5.32 reports the dispatcher as Execute. Only this form can
        // qualify under Execute, and the server and tool live in rawInput.
        if candidate.name == "call_mcp_tool" {
            let input = candidate.raw_input;
            return input.get("ToolName").and_then(Value::as_str) == Some(tool)
                && candidate.title.strip_prefix("MCP Tool ") == Some(tool)
                && input
                    .get("ServerName")
                    .and_then(Value::as_str)
                    .is_some_and(|name| matches_agy_server_name(name, server))
                && input.get("Arguments").is_none_or(Value::is_object)
                && input
                    .keys()
                    .all(|key| matches!(key.as_str(), "ServerName" | "ToolName" | "Arguments"));
        }

        // agy 1.5.20 names the tool directly (real-session step 8).
        candidate.kind == RouterMcpToolCallKind::Other
            && candidate.title.strip_prefix("Run ") == Some(candidate.name)
            && candidate
                .name
                .strip_prefix("mcp_")
                .and_then(|name| name.strip_suffix(tool))
                .and_then(|name| name.strip_suffix('_'))
                .is_some_and(|name| matches_agy_server_name(name, server))
    }

    /// agy 1.6.4 shows a refusal, `cancelled` and an error alike as "user
    /// denied" (docs/upstream-workarounds/uw-23-antigravity-unanswered-ask-denied.md).
    fn no_answer_carrier(&self, ask: UnansweredAskKind) -> NoAnswerCarrier {
        match ask {
            UnansweredAskKind::Permission | UnansweredAskKind::Question => {
                NoAnswerCarrier::CancelledThenMessage
            }
        }
    }
}

/// In multi-session runs agy may append an eight-digit lowercase hex suffix.
fn matches_agy_server_name(candidate: &str, expected_server: &str) -> bool {
    candidate == expected_server
        || candidate
            .strip_prefix(expected_server)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(|suffix| {
                suffix.len() == 8
                    && suffix
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
}

#[cfg(test)]
#[path = "antigravity_behavior_test.rs"]
mod tests;
