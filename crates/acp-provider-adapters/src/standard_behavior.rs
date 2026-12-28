use acp_client_runtime::{
    PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts, ProviderUpdate,
};
use session_event_model::{PromptContent, ProviderSubmission, SkillSourceError, SkillView};

/// Explicit direct-runtime control; configured Host providers use their own behavior.
pub struct StandardAcpBehavior;

impl ProviderBehavior for StandardAcpBehavior {
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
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
        acp_client_runtime::AutoPermissionMode::UNREALIZED
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        let skill_view = match update {
            ProviderUpdate::SessionAdmitted | ProviderUpdate::Commands { .. } => Some(
                SkillView::Unavailable(SkillSourceError::UnestablishedClassification),
            ),
            ProviderUpdate::SessionClosed => Some(SkillView::Unknown),
            ProviderUpdate::ToolStatus { .. } => None,
        };
        Ok(ProviderFacts {
            offered_commands: Vec::new(),
            skill_view,
            compaction: None,
        })
    }

    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        if !submission.selected.is_empty() {
            return Err(ProviderError::SourceUnavailable);
        }
        Ok(submission.content)
    }

    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        Err(ProviderError::Unsupported)
    }
}

#[cfg(test)]
#[path = "standard_behavior_test.rs"]
mod tests;
