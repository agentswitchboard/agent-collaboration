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

fn report_options(values: &[String; 4]) -> Vec<ProviderConfigOption> {
    SETTINGS
        .into_iter()
        .zip(values)
        .map(|(kind, value)| ProviderConfigOption {
            id: kind.as_str().to_owned(),
            name: kind.as_str().to_owned(),
            category: Some(kind),
            current_value: ProviderConfigValue::Select(value.clone()),
            choices: vec![],
        })
        .collect()
}

fn reported_values(catalog: &ProviderSettingsCatalog) -> [String; 4] {
    SETTINGS.map(|kind| {
        let ProviderConfigValue::Select(value) =
            &catalog.config_option(kind).expect("reported").current_value
        else {
            panic!("select")
        };
        value.clone()
    })
}

/// The reference model folds the three reports in wire order. The owner
/// receives them in an independently drawn order, including delayed readbacks.
#[hegel::test(test_cases = 100)]
fn each_setting_follows_its_last_provider_frame(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut current = ProviderSettingsCatalog::default();
    let mut expected = SETTINGS.map(|kind| format!("initial-{kind:?}"));
    current.config_options = report_options(&expected);
    let rounds = case.draw(gs::integers::<u64>().min_value(2).max_value(16));
    for round in 0..rounds {
        let changed = case.draw(gs::integers::<usize>().max_value(3));
        let answer = case.draw(gs::integers::<usize>().max_value(2));
        let config_first = case.draw(gs::booleans());
        let baseline = expected.clone();
        let mut incoming = Vec::new();
        for index in 0..3 {
            let frame = round * 3 + u64::try_from(index).unwrap() + 1;
            if index == answer {
                let mut reply = ProviderSettingsCatalog::default();
                let mut stale = baseline.clone();
                stale[changed] = format!("answer-{frame}");
                expected[changed] = stale[changed].clone();
                reply.config_options = report_options(&stale);
                reply.reported_at.insert(SETTINGS[changed], frame);
                incoming.push(Ok(reply));
            } else {
                let first_update = index == 0 || (answer == 0 && index == 1);
                let update = if first_update == config_first {
                    expected = SETTINGS.map(|kind| format!("options-{kind:?}-{frame}"));
                    ProviderSettingsUpdate::ConfigOptions {
                        options: report_options(&expected),
                        model_reasoning: None,
                    }
                } else {
                    expected[0] = format!("mode-{frame}");
                    ProviderSettingsUpdate::CurrentMode(expected[0].clone())
                };
                incoming.push(Err(ProviderSettingsUpdate::Ordered {
                    frame,
                    update: Box::new(update),
                }));
            }
        }
        while !incoming.is_empty() {
            let index = case.draw(gs::integers::<usize>().max_value(incoming.len() - 1));
            match incoming.remove(index) {
                Ok(reply) => current = current.merge_readback(&reply),
                Err(update) => current.apply_update(update),
            }
        }
        assert_eq!(reported_values(&current), expected);
        assert_eq!(
            current.effective_settings().mode.as_ref(),
            Some(&expected[0])
        );
    }
}
