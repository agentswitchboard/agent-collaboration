use acp_client_runtime::{
    NoAnswerCarrier, PreparedCompact, ProviderBehavior, ProviderError, ProviderFacts,
    ProviderUpdate, UnansweredAskKind,
};
use session_event_model::{PromptContent, ProviderSubmission};

pub struct TestProviderBehavior;
impl ProviderBehavior for TestProviderBehavior {
    fn decode_connection_auth_status(
        &self,
        method: &str,
        params: &serde_json::Value,
    ) -> Option<session_event_model::ProviderAuthStatus> {
        if method != "_auth/status_update" {
            return None;
        }
        session_event_model::session_profile_codec::decode_connection_auth_status(params.clone())
            .ok()
    }
    fn question_extension(&self) -> Option<&dyn acp_client_runtime::ProviderQuestionExtension> {
        Some(&TestQuestionExtension)
    }
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        acp_client_runtime::ProviderInitializationAuthentication::NotRequested
    }
    fn can_reuse_setting_confirmation(
        &self,
        _kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        true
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
    fn observe(&self, _: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        Ok(ProviderFacts::default())
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        if !submission.selected.is_empty() {
            return Err(ProviderError::Unsupported);
        }
        Ok(submission.content)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        Err(ProviderError::Unsupported)
    }
}

/// Claude's declaration of auto: its own `auto`, with `acceptEdits` as the
/// fallback it may land on. Everything else is the plain test behaviour.
pub struct ClaudeLikeAutoBehavior;
impl ProviderBehavior for ClaudeLikeAutoBehavior {
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        TestProviderBehavior.initialization_authentication()
    }
    fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        TestProviderBehavior.can_reuse_setting_confirmation(kind)
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        TestProviderBehavior.model_metadata_source()
    }
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        TestProviderBehavior.decode_model_metadata(value)
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        acp_client_runtime::AutoPermissionMode {
            realized_by: Some("auto"),
            fallback: Some("acceptEdits"),
            realization: acp_client_runtime::AutoRealization::Unknown,
            stand_in_reason: None,
        }
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        TestProviderBehavior.observe(update)
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        TestProviderBehavior.prepare(submission)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        TestProviderBehavior.compact()
    }
}

/// An agent that hears an ask without an answer as these fields say. Everything
/// else is the plain test behaviour.
pub struct NoAnswerCarrierBehavior {
    pub permission: NoAnswerCarrier,
    pub question: NoAnswerCarrier,
}
impl ProviderBehavior for NoAnswerCarrierBehavior {
    fn question_extension(&self) -> Option<&dyn acp_client_runtime::ProviderQuestionExtension> {
        Some(&TestQuestionExtension)
    }
    fn no_answer_carrier(&self, ask: UnansweredAskKind) -> NoAnswerCarrier {
        match ask {
            UnansweredAskKind::Permission => self.permission,
            UnansweredAskKind::Question => self.question,
        }
    }
    fn initialization_authentication(
        &self,
    ) -> acp_client_runtime::ProviderInitializationAuthentication {
        TestProviderBehavior.initialization_authentication()
    }
    fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        TestProviderBehavior.can_reuse_setting_confirmation(kind)
    }
    fn model_metadata_source(&self) -> acp_client_runtime::ModelMetadataSource {
        TestProviderBehavior.model_metadata_source()
    }
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        TestProviderBehavior.decode_model_metadata(value)
    }
    fn auto_permission_mode(&self) -> acp_client_runtime::AutoPermissionMode {
        TestProviderBehavior.auto_permission_mode()
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        TestProviderBehavior.observe(update)
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        TestProviderBehavior.prepare(submission)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        TestProviderBehavior.compact()
    }
}

pub struct TestQuestionExtension;

impl acp_client_runtime::ProviderQuestionExtension for TestQuestionExtension {
    fn method(&self) -> &'static str {
        "test/ask_question"
    }
    fn decode_request(
        &self,
        params: &serde_json::Value,
    ) -> Option<acp_client_runtime::ExtensionQuestionRequest> {
        decode_test_question(params.clone())
    }
}

pub fn decode_test_question(
    params: serde_json::Value,
) -> Option<acp_client_runtime::ExtensionQuestionRequest> {
    use acp_client_runtime::{
        ExtensionChoiceOption, ExtensionQuestionItem, ExtensionQuestionRequest,
    };
    let questions = params
        .get("questions")?
        .as_array()?
        .iter()
        .map(|item| {
            let options = item
                .get("options")?
                .as_array()?
                .iter()
                .map(|option| {
                    Some(ExtensionChoiceOption {
                        id: option.get("id")?.as_str()?.into(),
                        label: option.get("label")?.as_str()?.into(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(ExtensionQuestionItem {
                id: item.get("id")?.as_str()?.into(),
                prompt: item.get("prompt")?.as_str()?.into(),
                allow_multiple: item
                    .get("allowMultiple")
                    .map_or(Some(false), serde_json::Value::as_bool)?,
                options,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(ExtensionQuestionRequest {
        tool_call_id: params.get("toolCallId")?.as_str()?.into(),
        title: params
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        questions,
        codec: std::sync::Arc::new(TestQuestionExtension),
    })
}

impl acp_client_runtime::ExtensionQuestionReplyCodec for TestQuestionExtension {
    fn encode_answered(&self, answers: &[(String, Vec<String>)]) -> serde_json::Value {
        serde_json::json!(answers)
    }
    fn encode_declined(&self) -> serde_json::Value {
        serde_json::json!("declined")
    }
    fn encode_cancelled(&self) -> serde_json::Value {
        serde_json::json!({"outcome":{"outcome":"cancelled"}})
    }
}
