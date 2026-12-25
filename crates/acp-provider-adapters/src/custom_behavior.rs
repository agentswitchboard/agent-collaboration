//! The capabilities a local agent can declare beyond standard ACP.
use crate::StandardAcpBehavior;
use acp_client_runtime::{
    McpToolSchemaPatterns, PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts,
    ProviderUpdate, SteerWire,
};
use serde::Deserialize;
use session_event_model::{PromptContent, ProviderSubmission};

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomAcpExtras {
    steer: Option<Steer>,
    compact_command: Option<SlashCommand>,
    tool_schema_patterns: Option<PatternDialect>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Steer {
    SecondPrompt,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum PatternDialect {
    Re2,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(try_from = "String")]
struct SlashCommand(String);

impl TryFrom<String> for SlashCommand {
    type Error = &'static str;
    fn try_from(command: String) -> Result<Self, Self::Error> {
        if !command.starts_with('/')
            || command.len() < 2
            || command.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("compactCommand must be a slash command");
        }
        Ok(Self(command))
    }
}

pub struct CustomAcpBehavior(pub CustomAcpExtras);

impl ProviderBehavior for CustomAcpBehavior {
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        StandardAcpBehavior.initialization_authentication()
    }
    fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        StandardAcpBehavior.can_reuse_setting_confirmation(kind)
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        StandardAcpBehavior.model_metadata_source()
    }
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        StandardAcpBehavior.decode_model_metadata(value)
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        StandardAcpBehavior.auto_permission_mode()
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        StandardAcpBehavior.observe(update)
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        StandardAcpBehavior.prepare(submission)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        let Some(command) = &self.0.compact_command else {
            return StandardAcpBehavior.compact();
        };
        Ok(PreparedCompact::Prompt(vec![
            PromptContent::text(command.0.clone()).map_err(|_| ProviderError::Unsupported)?,
        ]))
    }
    fn steer_wire(&self) -> SteerWire {
        match self.0.steer {
            Some(Steer::SecondPrompt) => SteerWire::ConcurrentPrompt,
            None => StandardAcpBehavior.steer_wire(),
        }
    }
    fn mcp_tool_schema_patterns(&self) -> McpToolSchemaPatterns {
        match self.0.tool_schema_patterns {
            Some(PatternDialect::Re2) => McpToolSchemaPatterns::Re2,
            None => StandardAcpBehavior.mcp_tool_schema_patterns(),
        }
    }
}

#[cfg(test)]
#[path = "custom_behavior_test.rs"]
mod tests;
