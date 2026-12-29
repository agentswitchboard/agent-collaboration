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
    NoAnswerCarrier, PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts,
    ProviderUpdate, RouterMcpToolCallCandidate, RouterMcpToolCallKind, SteerWire,
    UnansweredAskKind,
};
use serde_json::Value;
use session_event_model::{PromptContent, ProviderSubmission, SkillSourceError, SkillView};

#[derive(Default)]
pub struct AntigravityAcpBehavior {
    api_key: Option<Box<dyn AsRef<str> + Send + Sync>>,
    settings: ProgramSettings,
}

/// Reads the settings each time. `None` when they cannot be read.
type ReadSettings = Box<dyn Fn() -> Option<Value> + Send + Sync>;

/// The settings this program runs on, for the person's own rules.
enum ProgramSettings {
    AtStart(Value),
    Now(ReadSettings),
}

impl Default for ProgramSettings {
    fn default() -> Self {
        Self::AtStart(Value::Null)
    }
}

impl ProgramSettings {
    /// Whether the answer is the person's. It is when nobody knows what they want.
    fn restrict(&self, server: &str, tool: &str) -> bool {
        let restricts = |settings: &Value| {
            switchboard_harness_baseline::antigravity_settings_restrict(settings, server, tool)
        };
        match self {
            Self::AtStart(settings) => restricts(settings),
            Self::Now(read) => read().is_none_or(|settings| restricts(&settings)),
        }
    }
}

impl AntigravityAcpBehavior {
    /// Retain the caller's secret container, exposing the key only for ACP authentication.
    pub fn with_api_key(key: impl AsRef<str> + Send + Sync + 'static) -> Self {
        Self {
            api_key: Some(Box::new(key)),
            settings: ProgramSettings::default(),
        }
    }

    /// A Router tool that the person's rules in `settings` deny, or want to be asked for, is
    /// theirs to answer.
    #[must_use]
    pub fn with_settings(mut self, settings: Value) -> Self {
        self.settings = ProgramSettings::AtStart(settings);
        self
    }

    /// The same for a program on the person's own settings, which they change while it runs.
    /// `read` is asked for each tool call; `None` leaves the answer to the person.
    #[must_use]
    pub fn reading_settings(
        mut self,
        read: impl Fn() -> Option<Value> + Send + Sync + 'static,
    ) -> Self {
        self.settings = ProgramSettings::Now(Box::new(read));
        self
    }
}

impl std::fmt::Debug for AntigravityAcpBehavior {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AntigravityAcpBehavior")
            .finish_non_exhaustive()
    }
}

impl ProviderBehavior for AntigravityAcpBehavior {
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        use acp_client_runtime::ProviderInitializationAuthentication;
        match self.api_key.as_deref() {
            None => ProviderInitializationAuthentication::NotRequested,
            Some(key) => ProviderInitializationAuthentication::RequiredAgentMethodWithMeta {
                method_id: "gemini-api-key",
                meta: serde_json::Map::from_iter([(
                    "apiKey".to_owned(),
                    Value::String(key.as_ref().to_owned()),
                )]),
            },
        }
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
        if self.settings.restrict(server, tool) {
            return false;
        }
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
