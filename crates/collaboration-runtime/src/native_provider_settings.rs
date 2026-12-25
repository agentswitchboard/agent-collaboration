//! Native setting precedence and supported provider writes, without mode aliases.
use super::{
    Identity, ProviderModelEntry, SessionCommandPort, ThreadMethodError, Value, command_error,
};
use collaboration_contracts::SetSessionSettingCommand;
use message_board::SessionRef;

pub(super) enum NativeSettingsSource {
    TurnStart,
    SettingsUpdate,
    Resume,
}

pub(super) struct NativeProviderSettings {
    model: Option<String>,
    effort: Option<NativeEffortIntent>,
    intent: session_event_model::SettingApplicationIntent,
}

enum NativeEffortIntent {
    ProviderSettings,
    ProviderValue(String),
}

pub(super) fn parse_native_settings(
    params: &Value,
    catalog: &[ProviderModelEntry],
    source: NativeSettingsSource,
) -> Result<NativeProviderSettings, ThreadMethodError> {
    if matches!(source, NativeSettingsSource::SettingsUpdate) {
        let unsupported = [
            "approvalPolicy",
            "approvalsReviewer",
            "permissions",
            "sandboxPolicy",
            "cwd",
            "disabledPluginIds",
            "personality",
            "summary",
            "multiAgentMode",
        ];
        if unsupported
            .iter()
            .any(|key| params.get(key).is_some_and(|value| !value.is_null()))
            // Native clients send null or "default" without requesting an ACP
            // service-tier effect. Other values remain unsupported.
            || params.get("serviceTier").is_some_and(|value| {
                !value.is_null() && value.as_str() != Some("default")
            })
        {
            return Err(ThreadMethodError::Unsupported);
        }
    }
    let top_model = optional_string(params.get("model"))?;
    let top_effort = optional_string(params.get("effort"))?;
    let (model, effort) = match params.get("collaborationMode") {
        None | Some(Value::Null) => (top_model, top_effort),
        Some(mode) => {
            match mode.get("mode").and_then(Value::as_str) {
                Some("plan") => return Err(ThreadMethodError::Unsupported),
                Some("default") => {}
                _ => return Err(ThreadMethodError::InvalidParams),
            }
            let settings = mode
                .get("settings")
                .and_then(Value::as_object)
                .ok_or(ThreadMethodError::InvalidParams)?;
            match settings.get("developer_instructions") {
                None | Some(Value::Null) => {}
                Some(Value::String(_)) => return Err(ThreadMethodError::Unsupported),
                Some(_) => return Err(ThreadMethodError::InvalidParams),
            }
            let model = settings
                .get("model")
                .and_then(Value::as_str)
                .ok_or(ThreadMethodError::InvalidParams)?;
            let hint = optional_string(settings.get("reasoning_effort"))?;
            let selected = catalog.iter().find(|entry| entry.id() == model);
            // This declared model-only family delegates an unavailable mask hint.
            // Other Default masks keep their existing precedence and validation.
            let delegates_effort = matches!(source, NativeSettingsSource::SettingsUpdate)
                && top_model == Some(model)
                && !model.is_empty()
                && !model.contains('\0')
                && model != "provider-default"
                && top_effort.is_none()
                && hint.is_none_or(|value| !value.is_empty() && !value.contains('\0'))
                && selected.is_some_and(|entry| match entry.reasoning() {
                    crate::ProviderModelReasoning::ProviderSettings => true,
                    crate::ProviderModelReasoning::Select { choices, .. } => {
                        hint.is_some_and(|hint| !choices.iter().any(|choice| choice.value == hint))
                    }
                });
            let effort = if delegates_effort {
                "provider"
            } else {
                match hint {
                    Some(value) => value,
                    None => match selected.map(ProviderModelEntry::reasoning) {
                        Some(crate::ProviderModelReasoning::Select { default_value, .. }) => {
                            default_value
                        }
                        Some(crate::ProviderModelReasoning::ProviderSettings) | None => "provider",
                    },
                }
            };
            (Some(model), Some(effort))
        }
    };
    if effort.is_some_and(str::is_empty) {
        return Err(ThreadMethodError::InvalidParams);
    }
    if matches!(source, NativeSettingsSource::SettingsUpdate)
        && effort.is_some_and(|value| value != "provider")
        && model.is_some_and(|id| {
            id == "provider-default"
                || catalog.iter().any(|entry| {
                    entry.id() == id
                        && matches!(
                            entry.reasoning(),
                            crate::ProviderModelReasoning::ProviderSettings
                        )
                })
        })
    {
        return Err(ThreadMethodError::Unsupported);
    }
    Ok(NativeProviderSettings {
        model: provider_model_override(model, catalog)?,
        effort: effort.map(|value| {
            if value == "provider" {
                NativeEffortIntent::ProviderSettings
            } else {
                NativeEffortIntent::ProviderValue(value.to_owned())
            }
        }),
        intent: match source {
            NativeSettingsSource::TurnStart => {
                session_event_model::SettingApplicationIntent::TurnContext
            }
            NativeSettingsSource::SettingsUpdate | NativeSettingsSource::Resume => {
                session_event_model::SettingApplicationIntent::ExplicitChange
            }
        },
    })
}

#[cfg(test)]
#[path = "native_provider_model_only_test.rs"]
mod model_only_tests;

fn optional_string(value: Option<&Value>) -> Result<Option<&str>, ThreadMethodError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(ThreadMethodError::InvalidParams),
    }
}

pub(super) async fn apply_native_settings(
    settings: NativeProviderSettings,
    commands: &dyn SessionCommandPort,
    target: &SessionRef,
    actor: &Identity,
    mut turn_notifications: Option<&mut Vec<Value>>,
) -> Result<(), ThreadMethodError> {
    // Each existing setting command validates against the provider's fresh catalogue.
    // A later refusal retains earlier confirmed effects; this adapter never rolls back.
    let expected_model = settings.model.clone();
    let effort = match settings.effort {
        Some(NativeEffortIntent::ProviderValue(value)) => Some(value),
        None | Some(NativeEffortIntent::ProviderSettings) => None,
    };
    for (setting_id, value) in [("model", settings.model), ("effort", effort)] {
        if let Some(value) = value {
            let result = commands
                .set_setting(SetSessionSettingCommand {
                    target: target.clone(),
                    setting_id: setting_id.into(),
                    value,
                    intent: settings.intent,
                    expected_model: (setting_id == "effort")
                        .then(|| expected_model.clone())
                        .flatten(),
                    actor: actor.clone(),
                })
                .await;
            match (result, turn_notifications.as_deref_mut()) {
                (Ok(()), _) => {}
                (
                    Err(collaboration_contracts::CommandFailure::AppliedNotSaved { message }),
                    Some(frames),
                ) => {
                    frames.push(serde_json::json!({"method":"warning","params":{
                        "threadId":super::thread_alias(target), "message":message
                    }}));
                }
                (Err(error), _) => return Err(command_error(error)),
            }
        }
    }
    Ok(())
}

pub(super) fn provider_model_override(
    requested: Option<&str>,
    catalog: &[ProviderModelEntry],
) -> Result<Option<String>, ThreadMethodError> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    if requested == "provider-default" {
        return Ok(None);
    }
    if catalog.iter().any(|model| model.id() == requested) {
        return Ok(Some(requested.to_owned()));
    }
    Err(ThreadMethodError::InvalidParams)
}
