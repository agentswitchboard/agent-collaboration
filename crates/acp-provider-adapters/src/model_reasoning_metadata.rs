//! Pure decoders for provider model descriptions; never discovers or selects models.

use provider_session_machines::{
    ModelReasoning, ModelReasoningEntry, ModelReasoningMetadata, ModelReasoningSelect,
    ModelReasoningUnknown, ProviderSettingChoice,
};
use serde_json::Value;
use std::collections::HashSet;
use vendor_protocol::acp::cursor_model_discovery::{
    CursorModelReasoning, decode_cursor_model_list,
};

pub(crate) fn decode_cursor_models(value: &Value) -> ModelReasoningMetadata {
    let decoded = || -> Result<ModelReasoningMetadata, ModelReasoningUnknown> {
        let descriptors =
            decode_cursor_model_list(value).map_err(|_| ModelReasoningUnknown::Malformed)?;
        let entries = descriptors
            .into_iter()
            .map(|descriptor| {
                let reasoning = match descriptor.reasoning {
                    CursorModelReasoning::Select {
                        config_id,
                        default_value,
                        choices,
                    } => ModelReasoningSelect::try_new(
                        config_id.to_string(),
                        choices
                            .into_iter()
                            .map(|choice| ProviderSettingChoice {
                                value: choice.value.to_string(),
                                label: choice.name,
                            })
                            .collect(),
                        default_value.to_string(),
                    )
                    .map_or_else(ModelReasoning::Unknown, ModelReasoning::Select),
                    CursorModelReasoning::Unavailable => {
                        ModelReasoning::Unknown(ModelReasoningUnknown::Unavailable)
                    }
                    CursorModelReasoning::Ambiguous => {
                        ModelReasoning::Unknown(ModelReasoningUnknown::Ambiguous)
                    }
                    CursorModelReasoning::Malformed => {
                        ModelReasoning::Unknown(ModelReasoningUnknown::Malformed)
                    }
                };
                ModelReasoningEntry::try_new(descriptor.model_id, reasoning)
            })
            .collect::<Result<Vec<_>, _>>()?;
        unique_models(entries)
    };
    decoded().unwrap_or_else(ModelReasoningMetadata::Unknown)
}

fn unique_models(
    entries: Vec<ModelReasoningEntry>,
) -> Result<ModelReasoningMetadata, ModelReasoningUnknown> {
    let mut ids = HashSet::new();
    if entries.iter().any(|row| !ids.insert(row.model_id())) {
        return Err(ModelReasoningUnknown::Ambiguous);
    }
    Ok(ModelReasoningMetadata::Available {
        per_model_descriptors: entries,
    })
}

#[cfg(test)]
#[path = "model_reasoning_metadata_test.rs"]
mod tests;
