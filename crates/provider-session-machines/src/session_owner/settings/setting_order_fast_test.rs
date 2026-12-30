use super::*;

#[test]
fn model_enforces_fast_off_only_when_the_merged_report_is_on() {
    for (current, stale) in [("on", "off"), ("off", "on")] {
        let mut state = fresh();
        command(
            &mut state,
            SessionOwnerCommand::SeedKeepFastOff {
                attempt: SettingApplication(uuid(90)),
            },
        );
        let generation = restore_live(&mut state, 1).generation;
        let setting = OwnerSetting {
            kind: Model,
            change: RunAttempt {
                generation,
                attempt: SettingApplication(uuid(2)),
            },
        };
        let auth = authorization(&command(&mut state, request(setting, 3, "haiku")));
        apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::Taken(auth.clone())),
        );
        notify(
            &mut state,
            generation,
            1,
            ["plan", "sonnet", "high", current],
        );
        let reply = catalogue(
            ["plan", "haiku", "high", stale],
            [None, Some(2), None, None],
        );
        let effects = apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                authorization: auth,
                observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                    value: SettingValueId("haiku".into()),
                    catalogue: reply.into_record(),
                    mode_reason: None,
                    fast: Some(FastFollowUp {
                        application: SettingApplication(uuid(4)),
                        input: input(generation, 5).input,
                    }),
                })),
            }),
        );
        assert!(effects.iter().any(|effect|matches!(effect,OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting{setting:s,..}) if *s==setting)));
        let effects = apply(
            &mut state,
            OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                setting,
                outcome: EffectOutcome::Applied,
            }),
        );
        let requested_off = effects.iter().any(|effect| {
            matches!(effect, OwnerEffect::Authorize {
                work: AuthorizedWork::Setting { setting, value, .. }, ..
            } if setting.kind == Fast && value.0 == "off")
        });
        assert_eq!(requested_off, current == "on");
        assert_eq!(
            effects.iter().any(|e| matches!(
                e,
                OwnerEffect::Reply(SessionOwnerReply::ModelFastFinished {
                    fast: ModelFastOutcome::ConfirmedOff,
                    ..
                })
            )),
            current == "off"
        );
    }
}

#[test]
fn fast_select_keeps_the_provider_id_in_the_catalogue_and_session_log() {
    let mut state = fresh();
    let generation = restore_live(&mut state, 1).generation;
    for (frame, id, speed) in [
        (1, "true", FastObserved::On),
        (2, "false", FastObserved::Off),
        (3, "turbo", FastObserved::On),
        (4, "standard", FastObserved::Off),
    ] {
        notify(&mut state, generation, frame, ["plan", "haiku", "high", id]);
        let snapshot = state.snapshot();
        assert_eq!(snapshot.effective_settings().fast, Some(speed));
        let name = if speed == FastObserved::Off {
            "off"
        } else {
            "on"
        };
        let value = SettingValueId(name.into());
        assert_eq!(
            snapshot
                .settings_catalogue
                .as_ref()
                .unwrap()
                .config_option(Fast)
                .unwrap()
                .current_value,
            ProviderConfigValue::Select(id.into())
        );
        assert_eq!(
            snapshot
                .projection
                .settings
                .as_ref()
                .unwrap()
                .config
                .iter()
                .find(|option| option.id == "fast")
                .unwrap()
                .value,
            session_event_model::ConfigValueState::Select(id.into())
        );
        assert_eq!(
            snapshot.settings[&Fast].value,
            ObservedSetting::Confirmed(value.clone())
        );
        assert_eq!(
            state.cell.settings[&Fast],
            SessionSetting::Current { value }
        );
    }
}

#[test]
fn a_model_answer_cannot_replace_a_refused_fast_observation() {
    let mut state = fresh();
    let generation = restore_live(&mut state, 1).generation;
    let fast = OwnerSetting {
        kind: Fast,
        change: RunAttempt {
            generation,
            attempt: SettingApplication(uuid(2)),
        },
    };
    let auth = setting_authorized(&mut state, fast, 3);
    let refused = catalogue(
        ["plan", "sonnet", "high", "true"],
        [None, None, None, Some(4)],
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: auth,
            observation: SettingObservation::Refused {
                current: Some(SettingValueId("on".into())),
                catalogue: Some(refused.into_record()),
            },
        }),
    );

    let model = SettingValueId("haiku".into());
    let (_, auth) = v2_test_support::send_setting(&mut state, input(generation, 5), &model);
    let answer = catalogue(
        ["plan", "haiku", "high", "false"],
        [None, Some(6), None, Some(4)],
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: auth,
            observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                value: model,
                catalogue: answer.into_record(),
                fast: None,
                mode_reason: None,
            })),
        }),
    );
    let snapshot = state.snapshot();
    assert_eq!(
        snapshot
            .settings_catalogue
            .as_ref()
            .unwrap()
            .fast_observed(),
        FastObserved::On
    );
    assert_eq!(
        snapshot
            .projection
            .settings
            .as_ref()
            .unwrap()
            .config
            .iter()
            .find(|option| option.id == "fast")
            .unwrap()
            .value,
        session_event_model::ConfigValueState::Select("true".into())
    );
    assert_eq!(
        snapshot.effective_settings().model.as_deref(),
        Some("haiku")
    );
    assert_eq!(snapshot.unresolved_settings[&Fast].observed.0, "on");
    assert_eq!(
        snapshot.settings[&Fast].value,
        ObservedSetting::Confirmed(SettingValueId("on".into()))
    );
}
