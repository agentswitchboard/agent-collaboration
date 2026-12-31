//! One session's advertised choices and the overrides applied at its next turn.
use super::connection::{Connection, Failure, LIMIT};
use provider_session_machines::ProviderSettingsCatalog;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
use switchboard_harness_contracts::{
    FastReadback, ModelReasoning, ModelReasoningEntry, ModelReasoningMetadata,
    ModelReasoningSelect, ModelReasoningUnknown, ProviderConfigOption, ProviderConfigValue,
    ProviderSettingChoice, ProviderSettingKind as Kind, ProviderSettingsCatalogRecord as Record,
    RequestedProviderSettings, SettingObservation, SettingReadback, SettingValueId,
};
use vendor_protocol::codex::{CollaborationModeListParams, ModelListParams};

fn choice(value: &str, label: Option<&str>) -> ProviderSettingChoice {
    ProviderSettingChoice {
        value: value.into(),
        label: label.filter(|v| !v.is_empty()).unwrap_or(value).into(),
    }
}

fn descriptor(model: &Value, id: &str) -> Result<ModelReasoningEntry, Failure> {
    let mut levels = Vec::new();
    for entry in model["supportedReasoningEfforts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let effort = entry["reasoningEffort"].as_str().ok_or(Failure::Invalid)?;
        levels.push(choice(effort, entry["description"].as_str()));
    }
    let reasoning = if levels.is_empty() {
        ModelReasoning::Unknown(ModelReasoningUnknown::Unavailable)
    } else {
        let default = model["defaultReasoningEffort"]
            .as_str()
            .ok_or(Failure::Invalid)?;
        ModelReasoning::Select(
            ModelReasoningSelect::try_new("effort".into(), levels, default.into())
                .map_err(|_| Failure::Invalid)?,
        )
    };
    ModelReasoningEntry::try_new(id.into(), reasoning).map_err(|_| Failure::Invalid)
}

fn modes(reply: &Value) -> Vec<ProviderSettingChoice> {
    let mut offered = Vec::new();
    for row in reply["data"].as_array().into_iter().flatten() {
        if let Some(mode @ ("default" | "plan")) = row["mode"].as_str()
            && !offered
                .iter()
                .any(|c: &ProviderSettingChoice| c.value == mode)
        {
            offered.push(choice(mode, row["name"].as_str()));
        }
    }
    offered
}

#[derive(Default)]
pub(crate) struct ActiveSettings {
    pub catalog: ProviderSettingsCatalog,
    pub restore_notices: Vec<String>,
    text_only: HashSet<String>,
}

impl Connection {
    pub async fn catalogue(&mut self) -> Result<ActiveSettings, Failure> {
        let mut choices = Vec::new();
        let mut descriptors = Vec::new();
        let mut selected = None;
        let mut text_only = HashSet::new();
        let mut models = HashSet::new();
        let mut cursor = Value::Null;
        let mut seen = HashSet::new();
        let mut bytes = 0usize;
        loop {
            let page = self
                .request::<ModelListParams>(json!({"limit":50,"cursor":cursor}))
                .await?;
            bytes = bytes.saturating_add(page.to_string().len());
            if bytes > LIMIT {
                return Err(Failure::Invalid);
            }
            for model in page
                .get("data")
                .and_then(Value::as_array)
                .ok_or(Failure::Invalid)?
            {
                let id = model["id"].as_str().ok_or(Failure::Invalid)?;
                if choices.len() >= 3200 || !models.insert(id.to_owned()) {
                    return Err(Failure::Invalid);
                }
                if model["isDefault"] == true {
                    selected = Some(id.to_owned());
                }
                if model["inputModalities"]
                    .as_array()
                    .is_some_and(|values| !values.iter().any(|v| v == "image"))
                {
                    text_only.insert(id.to_owned());
                }
                choices.push(choice(id, model["displayName"].as_str()));
                descriptors.push(descriptor(model, id)?);
            }
            cursor = page.get("nextCursor").cloned().unwrap_or(Value::Null);
            if cursor.is_null() {
                break;
            }
            if seen.len() >= 63
                || cursor
                    .as_str()
                    .is_none_or(|s| s.is_empty() || s.len() > 4096)
                || !seen.insert(cursor.clone())
            {
                return Err(Failure::Invalid);
            }
        }
        let model = selected.ok_or(Failure::Invalid)?;
        let modes = match self.request::<CollaborationModeListParams>(json!({})).await {
            Ok(reply) => modes(&reply),
            Err(Failure::Refused(..)) => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut settings = ActiveSettings {
            catalog: ProviderSettingsCatalog::from_record(Record {
                current_mode: modes
                    .iter()
                    .find(|m| m.value == "default")
                    .map(|m| m.value.clone()),
                modes,
                config_options: vec![option(Kind::Model, model.clone(), choices)],
                model_reasoning: ModelReasoningMetadata::Available {
                    per_model_descriptors: descriptors,
                },
                ..Default::default()
            }),
            restore_notices: Vec::new(),
            text_only,
        };
        settings.select_model(model, None);
        Ok(settings)
    }
}
fn option(
    kind: Kind,
    current: String,
    choices: Vec<ProviderSettingChoice>,
) -> ProviderConfigOption {
    let (id, name) = if kind == Kind::Model {
        ("model", "Model")
    } else {
        ("effort", "Effort")
    };
    ProviderConfigOption {
        id: id.into(),
        name: name.into(),
        category: Some(kind),
        current_value: ProviderConfigValue::Select(current),
        choices,
    }
}
impl ActiveSettings {
    fn select_model(&mut self, model: String, effort: Option<String>) {
        let choices = self
            .catalog
            .config_option(Kind::Model)
            .map(|o| o.choices.clone())
            .unwrap_or_default();
        let mut options = vec![option(Kind::Model, model.clone(), choices)];
        match self.catalog.model_reasoning.for_model(&model) {
            ModelReasoning::Select(levels) => {
                let current = effort
                    .filter(|v| levels.choices().iter().any(|c| c.value == *v))
                    .unwrap_or_else(|| levels.default_value().to_owned());
                options.push(option(Kind::Effort, current, levels.choices().to_vec()));
            }
            ModelReasoning::Unknown(_) => {}
        }
        self.catalog.config_options = options;
    }
    pub fn accepts_images(&self) -> bool {
        self.catalog
            .effective_settings()
            .model
            .is_none_or(|model| !self.text_only.contains(&model))
    }
    pub fn record(&self) -> Arc<Record> {
        self.catalog.clone().into_record()
    }
    pub fn validate(&self, requested: &RequestedProviderSettings) -> bool {
        let model = requested
            .model
            .clone()
            .or_else(|| self.catalog.effective_settings().model);
        if let Some(id) = &requested.model
            && !self.catalog.advertised_values(Kind::Model).contains(id)
        {
            return false;
        }
        if let Some(effort) = &requested.effort {
            let Some(id) = model else { return false };
            let ModelReasoning::Select(levels) = self.catalog.model_reasoning.for_model(&id) else {
                return false;
            };
            if !levels.choices().iter().any(|c| c.value == *effort) {
                return false;
            }
        }
        requested
            .mode
            .as_ref()
            .is_none_or(|mode| self.catalog.modes.iter().any(|item| item.value == *mode))
    }
    pub fn read_opening(&mut self, result: &Value, requested: RequestedProviderSettings) {
        let current = self.catalog.effective_settings();
        let model = result["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or(requested.model)
            .or(current.model);
        if let Some(model) = model {
            let effort = requested
                .effort
                .or_else(|| result["reasoningEffort"].as_str().map(str::to_owned));
            self.select_model(model, effort.clone());
            if self.catalog.config_option(Kind::Effort).is_none()
                && let Some(effort) = effort
            {
                self.catalog
                    .config_options
                    .push(option(Kind::Effort, effort, Vec::new()));
            }
        }
        self.catalog.current_mode = requested
            .mode
            .or_else(|| {
                result
                    .pointer("/collaborationMode/mode")
                    .and_then(Value::as_str)
                    .filter(|m| matches!(*m, "default" | "plan"))
                    .map(str::to_owned)
            })
            .or(current.mode);
    }
    pub fn apply(&mut self, kind: Kind, value: SettingValueId) -> SettingObservation {
        let effective = self.catalog.effective_settings();
        if kind == Kind::Fast || !self.catalog.advertised_values(kind).contains(&value.0) {
            let current = match kind {
                Kind::Mode => effective.mode,
                Kind::Model => effective.model,
                Kind::Effort => effective.effort,
                Kind::Fast => None,
            };
            return SettingObservation::Refused {
                current: current.map(SettingValueId),
                catalogue: Some(self.record()),
            };
        }
        match kind {
            Kind::Model => self.select_model(value.0.clone(), effective.effort),
            Kind::Mode => self.catalog.current_mode = Some(value.0.clone()),
            Kind::Effort => {
                if let Some(entry) = self
                    .catalog
                    .config_options
                    .iter_mut()
                    .find(|o| o.category == Some(Kind::Effort))
                {
                    entry.current_value = ProviderConfigValue::Select(value.0.clone());
                }
            }
            Kind::Fast => return SettingObservation::Unknown,
        }
        SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
            value,
            catalogue: self.record(),
            fast: FastReadback::NotOffered,
            mode_reason: None,
        }))
    }
    pub fn turn_parameters(&self, mut params: Value) -> Result<Value, Failure> {
        let fields = params.as_object_mut().ok_or(Failure::Invalid)?;
        fields.insert("approvalsReviewer".into(), json!("auto_review"));
        let settings = self.catalog.effective_settings();
        if let Some(model) = settings.model {
            fields.insert("model".into(), json!(model));
            if let Some(effort) = &settings.effort {
                fields.insert("effort".into(), json!(effort));
            }
            // Omitting this field keeps the prior collaboration mode, even after leaving Plan.
            if let Some(mode) = settings.mode.as_deref()
                && self
                    .catalog
                    .modes
                    .iter()
                    .any(|offered| offered.value == mode)
            {
                fields.insert("collaborationMode".into(),json!({
                    "mode":mode,
                    "settings":{"model":model,"reasoning_effort":settings.effort,"developer_instructions":null}
                }));
            }
        }
        Ok(params)
    }
}

impl ActiveSettings {
    pub fn report(
        &self,
        capabilities: session_event_model::CapabilityReport,
    ) -> switchboard_harness_contracts::SetupReport<
        session_event_model::CapabilityReport,
        session_event_model::SessionSettings,
    > {
        use switchboard_harness_contracts::{ObservedSetting, SettingEvidence, SetupReport};
        let settings = self.catalog.to_session_settings();
        let observed = [
            (Kind::Mode, &settings.mode),
            (Kind::Model, &settings.model),
            (Kind::Effort, &settings.effort),
        ]
        .into_iter()
        .filter_map(|(kind, value)| {
            Some((
                kind,
                SettingEvidence {
                    value: ObservedSetting::Confirmed(SettingValueId(value.clone()?)),
                    cause: None,
                },
            ))
        })
        .collect();
        SetupReport {
            settings,
            observed,
            capabilities,
        }
    }
}
