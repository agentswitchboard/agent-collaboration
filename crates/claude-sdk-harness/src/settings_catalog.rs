use crate::protocol::{Notice, Notification};
use provider_session_machines::ProviderSettingsCatalog;
use serde::Deserialize;
use serde_json::Value;
use session_event_model::{CapabilityReport, SessionSettings};
use switchboard_harness_contracts::{
    FastObserved, FastReadback, InputId, ObservedSetting, ProviderConfigOption,
    ProviderConfigValue, ProviderSettingChoice, ProviderSettingKind, ProviderSettingsCatalogRecord,
    SettingApplication, SettingEvidence, SettingObservation, SettingReadback, SettingValueId,
    SetupReport,
};
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    value: String,
    display_name: String,
    resolved_model: Option<String>,
    #[serde(default)]
    supported_effort_levels: Vec<String>,
    #[serde(default)]
    supports_fast_mode: bool,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub session_id: String,
    pub permission_mode: String,
    pub model: String,
    pub effort: Option<String>,
    pub fast_mode_state: Option<String>,
    pub models: Vec<ModelInfo>,
}
pub(crate) fn is_model_name(value: &str) -> bool {
    let name = value.trim();
    !(name.is_empty() || name.starts_with('<') && name.ends_with('>'))
}
fn sole_usage_model(usage: &Value) -> Option<&str> {
    let mut models = usage
        .as_object()?
        .keys()
        .map(String::as_str)
        .filter(|name| is_model_name(name));
    let model = models.next()?;
    models.next().is_none().then_some(model)
}
fn choice(name: &str) -> ProviderSettingChoice {
    ProviderSettingChoice {
        value: name.into(),
        label: name.into(),
    }
}
fn option(
    kind: ProviderSettingKind,
    current: &str,
    choices: Vec<ProviderSettingChoice>,
) -> ProviderConfigOption {
    ProviderConfigOption {
        id: kind.as_str().into(),
        name: kind.as_str().into(),
        category: Some(kind),
        current_value: ProviderConfigValue::Select(current.into()),
        choices,
    }
}
pub fn capabilities() -> CapabilityReport {
    CapabilityReport {
        load: true,
        resume: true,
        close: true,
        fork: true,
        steer: true,
        queue: Some(session_event_model::QueueSupport {
            kind: session_event_model::QueueCapability::Router,
            can_cancel: true,
        }),
        modes: true,
        config_options: true,
        elicitation: true,
        usage: true,
        prompt_content: session_event_model::PromptContentCapabilities {
            image: true,
            audio: false,
            embedded_context: true,
        },
        ..Default::default()
    }
}
impl Settings {
    pub fn catalogue(&self) -> ProviderSettingsCatalog {
        let current = self
            .models
            .iter()
            .find(|m| m.value == self.model || m.resolved_model.as_ref() == Some(&self.model));
        let models = self
            .models
            .iter()
            .map(|m| ProviderSettingChoice {
                value: m.value.clone(),
                label: m.display_name.clone(),
            })
            .collect();
        let mut options = vec![option(ProviderSettingKind::Model, &self.model, models)];
        if self.effort.is_some() || current.is_some_and(|m| !m.supported_effort_levels.is_empty()) {
            let level = self.effort.as_deref().unwrap_or("default");
            let levels = current
                .into_iter()
                .flat_map(|m| {
                    m.supported_effort_levels
                        .iter()
                        .filter(|v| v.as_str() != "default")
                        .map(|v| choice(v))
                })
                .chain([choice("default")])
                .collect();
            options.push(option(ProviderSettingKind::Effort, level, levels));
        }
        if let Some(state) = &self.fast_mode_state
            && (current.is_some_and(|m| m.supports_fast_mode) || state != "off")
        {
            options.push(option(
                ProviderSettingKind::Fast,
                state,
                vec![choice("off"), choice("on")],
            ));
        }
        ProviderSettingsCatalog::from_record(ProviderSettingsCatalogRecord {
            current_mode: Some(self.permission_mode.clone()),
            modes: [
                "default",
                "acceptEdits",
                "auto",
                "plan",
                "dontAsk",
                "bypassPermissions",
            ]
            .into_iter()
            .map(choice)
            .collect(),
            config_options: options,
            ..Default::default()
        })
    }
    pub fn reconcile(&mut self, n: &Notification) -> bool {
        let before = self.catalogue().to_session_settings();
        let data = &n.params;
        let model = if n.method == Notice::Init {
            self.effort = data["effort"].as_str().map(String::from);
            self.fast_mode_state = data["fastModeState"].as_str().map(String::from);
            data["model"].as_str()
        } else if n.method == Notice::Assistant && data["parent_tool_use_id"].is_null() {
            data.pointer("/message/model").and_then(Value::as_str)
        } else if n.method == Notice::Result && self.model.is_empty() {
            data.get("modelUsage").and_then(sole_usage_model)
        } else {
            None
        };
        if let Some(m) = model.filter(|m| is_model_name(m)) {
            self.model = m.into();
        }
        if matches!(n.method, Notice::Init | Notice::Compact)
            && let Some(mode) = data["permissionMode"].as_str()
        {
            self.permission_mode = mode.into();
        }
        before != self.catalogue().to_session_settings()
    }
    pub(crate) fn confirm(
        &mut self,
        kind: ProviderSettingKind,
        result: &Value,
    ) -> SettingObservation {
        let outcome = self.apply(kind, result);
        let SettingObservation::Applied(value) = outcome else {
            return outcome;
        };
        let catalog = self.catalogue();
        let fast = match catalog.fast_observed() {
            FastObserved::NoOption => FastReadback::NotOffered,
            FastObserved::Off => FastReadback::Off,
            FastObserved::On => FastReadback::On {
                application: SettingApplication(uuid::Uuid::now_v7()),
                input: InputId::generate(),
            },
        };
        SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
            value,
            catalogue: catalog.into_record(),
            fast,
            mode_reason: None,
        }))
    }
    fn apply(&mut self, kind: ProviderSettingKind, result: &Value) -> SettingObservation {
        let Some(value) = result["value"]
            .as_str()
            .filter(|_| result["applied"] == true)
        else {
            return SettingObservation::Unknown;
        };
        match kind {
            ProviderSettingKind::Mode => self.permission_mode = value.into(),
            ProviderSettingKind::Model => {
                if !is_model_name(value) {
                    return SettingObservation::Unknown;
                }
                if self.model != value {
                    self.effort = None;
                }
                self.model = value.into()
            }
            ProviderSettingKind::Effort => self.effort = Some(value.into()),
            ProviderSettingKind::Fast => self.fast_mode_state = Some(value.into()),
        }
        SettingObservation::Applied(SettingValueId(value.into()))
    }
}
pub(crate) fn report(
    catalog: &ProviderSettingsCatalog,
) -> SetupReport<CapabilityReport, SessionSettings> {
    let settings = catalog.to_session_settings();
    let mut observed = std::collections::BTreeMap::new();
    for (kind, val) in [
        (ProviderSettingKind::Mode, settings.mode.clone()),
        (ProviderSettingKind::Model, settings.model.clone()),
        (ProviderSettingKind::Effort, settings.effort.clone()),
        (
            ProviderSettingKind::Fast,
            match catalog.fast_observed() {
                FastObserved::On => Some("on".into()),
                FastObserved::Off => Some("off".into()),
                FastObserved::NoOption => None,
            },
        ),
    ] {
        if let Some(value) = val {
            observed.insert(
                kind,
                SettingEvidence {
                    value: ObservedSetting::Confirmed(SettingValueId(value)),
                    cause: None,
                },
            );
        }
    }
    SetupReport {
        settings,
        observed,
        capabilities: capabilities(),
    }
}

#[cfg(test)]
#[path = "settings_catalog_test.rs"]
mod tests;
