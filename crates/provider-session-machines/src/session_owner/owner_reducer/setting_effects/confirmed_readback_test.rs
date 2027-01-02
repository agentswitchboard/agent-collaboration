use crate::session_owner::{
    tests::{apply, authorization, command, fresh, input, restore_live, uuid},
    *,
};
use crate::{ProviderConfigOption, ProviderConfigValue, ProviderSettingsCatalogRecord};
use ProviderSettingKind::{Effort, Mode, Model};

#[test]
fn mode_readback_preserves_confirmed_selections_but_model_readback_reconciles_them() {
    let mut state = fresh();
    let generation = restore_live(&mut state, 1).generation;
    for (number, kind, requested, mode, model, effort) in [
        (2, Model, "fable", "agent", "fable", "low"),
        (3, Mode, "plan", "plan", "sonnet", "default"),
        (4, Model, "sonnet", "agent", "sonnet", "default"),
        (5, Effort, "high", "agent", "sonnet", "high"),
    ] {
        let setting = OwnerSetting {
            change: RunAttempt {
                generation,
                attempt: SettingApplication(uuid(number)),
            },
            kind,
        };
        let value = SettingValueId(requested.into());
        let offer = authorization(&command(
            &mut state,
            SessionOwnerCommand::Set {
                input: input(generation, number * 10).input,
                setting,
                value: value.clone(),
                expected_model: None,
            },
        ));
        apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::Taken(offer.clone())),
        );
        let catalogue = ProviderSettingsCatalogRecord {
            current_mode: Some(mode.into()),
            // The mode answer echoes stale selections from before the model report.
            reported_at: if kind == Mode {
                [(Mode, number)].into()
            } else {
                [(Mode, number), (Model, number), (Effort, number)].into()
            },
            config_options: [(Model, "model", model), (Effort, "effort", effort)]
                .into_iter()
                .map(|(category, id, selection)| ProviderConfigOption {
                    id: id.into(),
                    name: id.into(),
                    category: Some(category),
                    current_value: ProviderConfigValue::Select(selection.into()),
                    choices: Vec::new(),
                })
                .collect(),
            ..Default::default()
        };

        let effects = apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                authorization: offer,
                observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                    value,
                    catalogue: Arc::new(catalogue),
                    fast: None,
                    mode_reason: None,
                })),
            }),
        );

        let (expected_model, expected_effort) = if kind == Mode {
            ("fable", "low")
        } else {
            (model, effort)
        };
        for (category, expected) in [
            (Mode, mode),
            (Model, expected_model),
            (Effort, expected_effort),
        ] {
            assert_eq!(
                state.ports.observed[&category].value,
                ObservedSetting::Confirmed(SettingValueId(expected.into()))
            );
        }
        let published = state
            .ports
            .settings_catalogue
            .as_ref()
            .expect("accepted catalogue")
            .to_session_settings();
        assert_eq!(published.mode.as_deref(), Some(mode));
        assert_eq!(published.model.as_deref(), Some(expected_model));
        assert_eq!(published.effort.as_deref(), Some(expected_effort));
        assert_eq!(state.snapshot().projection.settings, Some(published));

        assert!(effects.iter().any(|effect| matches!(effect,
            OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting { setting: saved, value })
                if *saved == setting && value.0 == requested
        )));
        apply(
            &mut state,
            OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                setting,
                outcome: EffectOutcome::Applied,
            }),
        );
    }
}
