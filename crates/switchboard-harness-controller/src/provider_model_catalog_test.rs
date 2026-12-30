use super::*;
use provider_session_machines::ProviderSettingKind;
use provider_session_machines::{ProviderConfigOption, ProviderConfigValue, ProviderSettingChoice};

#[test]
fn empty_catalogue_advertises_only_the_provider_default() {
    let entries = model_entries(&ProviderSettingsCatalog::default());
    assert_eq!(
        entries,
        [ProviderModelEntry::try_new(
            "provider-default".into(),
            "Use provider settings".into(),
            "Use provider settings".into()
        )
        .expect("default entry")]
    );
}

#[test]
fn model_choices_replace_provider_default_in_agent_order() {
    let catalog = ProviderSettingsCatalog::from_record(
        provider_session_machines::ProviderSettingsCatalogRecord {
            reported_at: Default::default(),
            companion_base: Default::default(),
            model_reasoning: provider_session_machines::ModelReasoningMetadata::default(),
            current_mode: None,
            mode_observation: provider_session_machines::ProviderModeObservation::FromCatalogue,
            modes: Vec::new(),
            config_options: vec![ProviderConfigOption {
                id: "model".into(),
                name: "Model".into(),
                category: Some(ProviderSettingKind::Model),
                current_value: ProviderConfigValue::Select("model-b".into()),
                choices: vec![
                    ProviderSettingChoice {
                        value: "model-a".into(),
                        label: "Model A".into(),
                    },
                    ProviderSettingChoice {
                        value: "model-b".into(),
                        label: "Model B".into(),
                    },
                ],
            }],
        },
    );
    let entries = model_entries(&catalog);
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0],
        ProviderModelEntry::try_new(
            "model-a".into(),
            "Model A".into(),
            "Advertised by the provider".into()
        )
        .expect("entry")
    );
    assert_eq!(
        entries[1],
        ProviderModelEntry::try_new(
            "model-b".into(),
            "Model B".into(),
            "Advertised by the provider".into()
        )
        .expect("entry")
    );
}
