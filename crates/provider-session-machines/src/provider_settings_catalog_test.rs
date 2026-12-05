use super::*;
use session_event_model::{ConfigValue, ConfigValueState};

#[test]
fn current_config_values_preserve_select_and_boolean_kinds() {
    let catalog = ProviderSettingsCatalog::from_record(ProviderSettingsCatalogRecord {
        config_options: vec![
            ProviderConfigOption {
                id: "model".to_owned(),
                name: "Model".to_owned(),
                category: Some(ProviderSettingKind::Model),
                current_value: ProviderConfigValue::Select("model-a".to_owned()),
                choices: Vec::new(),
            },
            ProviderConfigOption {
                id: "autoRun".to_owned(),
                name: "Auto run".to_owned(),
                category: None,
                current_value: ProviderConfigValue::Boolean(true),
                choices: Vec::new(),
            },
        ],
        ..Default::default()
    });
    let settings = catalog.to_session_settings();
    assert_eq!(settings.model.as_deref(), Some("model-a"));
    assert_eq!(
        settings.config,
        vec![
            ConfigValue {
                id: "model".to_owned(),
                value: ConfigValueState::Select("model-a".to_owned())
            },
            ConfigValue {
                id: "autoRun".to_owned(),
                value: ConfigValueState::Boolean(true)
            },
        ]
    );
}

#[test]
fn fast_catalog_recognizes_standard_as_off_equivalent_and_validates_advertised_text() {
    use switchboard_harness_contracts::ProviderSettingChoice;

    let mut catalog = ProviderSettingsCatalog::from_record(ProviderSettingsCatalogRecord {
        config_options: vec![ProviderConfigOption {
            id: "speed".to_owned(),
            name: "Speed".to_owned(),
            category: Some(ProviderSettingKind::Fast),
            current_value: ProviderConfigValue::Select("standard".to_owned()),
            choices: vec![
                ProviderSettingChoice {
                    value: "standard".to_owned(),
                    label: "Standard".to_owned(),
                },
                ProviderSettingChoice {
                    value: "turbo".to_owned(),
                    label: "Turbo".to_owned(),
                },
            ],
        }],
        ..Default::default()
    });

    assert!(is_fast_off_select_value("standard"));
    assert_eq!(catalog.fast_observed(), FastObserved::Off);
    assert!(
        catalog
            .unavailable_selection(ProviderSettingKind::Fast, "off")
            .is_none()
    );
    assert!(
        catalog
            .unavailable_selection(ProviderSettingKind::Fast, "standard")
            .is_none()
    );
    assert!(
        catalog
            .unavailable_selection(ProviderSettingKind::Fast, "turbo")
            .is_none()
    );
    assert_eq!(
        catalog.unavailable_selection(ProviderSettingKind::Fast, "unknown-speed"),
        Some(vec!["standard".to_owned(), "turbo".to_owned()])
    );
    assert!(catalog.fast_value_matches("off"));
    assert!(catalog.fast_value_matches("standard"));
    assert!(!catalog.fast_value_matches("turbo"));

    catalog.config_options[0].current_value = ProviderConfigValue::Select("turbo".to_owned());
    assert_eq!(catalog.fast_observed(), FastObserved::On);
    assert!(catalog.fast_value_matches("turbo"));
    assert!(!catalog.fast_value_matches("off"));
}
