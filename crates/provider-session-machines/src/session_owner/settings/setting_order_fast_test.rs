use super::*;

#[test]
fn reopen_orders_saved_selections_before_fast_and_ignores_delayed_reports() {
    let mut state = fresh();
    command(
        &mut state,
        SessionOwnerCommand::SeedKeepFastOff {
            attempt: SettingApplication(uuid(90)),
        },
    );
    let run = open_wire(&mut state, 1);
    let application = |n| SettingApplication(uuid(n));
    let selection = |n, value: &str| RestoredSetting::Reapply {
        application: application(n),
        value: SettingValueId(value.into()),
    };
    let saved = ["default", "haiku", "high", "off"];
    let offered = |values, frames| {
        let mut options = catalogue(values, frames);
        for (option, value) in options.config_options.iter_mut().zip(saved) {
            option.choices.push(crate::ProviderSettingChoice {
                value: value.into(),
                label: value.into(),
            });
        }
        options
    };
    let initial = ["plan", "sonnet", "default", "off"];
    let mut event = restore_reply(run);
    let OwnerEvent::Wire(SessionWireResult::Restore {
        outcome: WireOutcome::Confirmed(load),
        ..
    }) = &mut event
    else {
        panic!("load")
    };
    load.catalogue = Arc::new(offered(initial, [None; 4]));
    load.model = Some(selection(2, "haiku"));
    load.effort = Some(selection(3, "high"));
    load.mode = RestoredMode::Reapply {
        application: application(4),
        value: SettingValueId("default".into()),
    };
    load.fast_fallback_application = Some(application(5));

    // The model answer carries an interleaved options report (frame 2).
    // The effort answer still has an older copy of the model.
    let mut effects = apply(&mut state, event);
    for (kind, value, values, frames) in [
        (
            Model,
            "haiku",
            ["plan", "haiku", "default", "off"],
            [2, 3, 2, 2],
        ),
        (
            Effort,
            "high",
            ["plan", "sonnet", "high", "off"],
            [2, 1, 4, 2],
        ),
    ] {
        let setting = effects
            .iter()
            .find_map(|effect| match effect {
                OwnerEffect::Wire(SessionWireRequest::RestoreModel { setting, .. })
                    if kind == Model =>
                {
                    Some(*setting)
                }
                OwnerEffect::Wire(SessionWireRequest::RestoreEffort { setting, .. })
                    if kind == Effort =>
                {
                    Some(*setting)
                }
                _ => None,
            })
            .expect("saved selection");
        effects = apply(
            &mut state,
            OwnerEvent::Wire(SessionWireResult::RestoreSetting {
                run,
                setting,
                outcome: RestoreSettingOutcome::Confirmed(SettingValueId(value.into())),
                catalogue: Some(Arc::new(offered(values, frames.map(Some)))),
            }),
        );
    }
    let (mode, base) = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreMode {
                setting, catalogue, ..
            }) => Some((*setting, catalogue)),
            _ => None,
        })
        .expect("saved mode");
    assert_eq!(base.effective_settings().model.as_deref(), Some("haiku"));
    assert_eq!(base.effective_settings().effort.as_deref(), Some("high"));

    // The mode setter itself enables Fast, without another notification.
    let mut reply = offered(["default", "haiku", "high", "on"], [5, 3, 4, 2].map(Some));
    reply.record_companion_base(Mode, base);
    let effects = apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run,
            setting: mode,
            outcome: RestoreModeOutcome::Confirmed(SettingValueId("default".into())),
            catalogue: Some(Arc::new(reply)),
        }),
    );
    let fast = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff {
                setting, catalogue, ..
            }) => {
                assert_eq!(catalogue.fast_observed(), FastObserved::On);
                Some(*setting)
            }
            _ => None,
        })
        .expect("Fast off after mode");
    assert_eq!(fast.change.attempt, application(5));
    let effects = apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::FastOff {
            run,
            setting: fast,
            observation: SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId("off".into())),
                cause: None,
            },
            catalogue: Some(Arc::new(offered(initial, [1, 1, 1, 6].map(Some)))),
        }),
    );
    assert!(effects.iter().any(|effect| matches!(effect,
        OwnerEffect::PrepareHost { catalogue, restore_notices, .. }
        if restore_notices.is_empty() && catalogue.companion_base.is_empty()
    )));
    finish_preparation(&mut state, run);
    let expected = Reports {
        values: saved,
        saved: None,
        held: None,
    };
    expected.check(&state, &[]);
    notify(&mut state, run.generation, 2, OPEN);
    expected.check(&state, &[]);

    // A subsequent live model change must still honor the saved Fast policy.
    let value = SettingValueId("sonnet".into());
    let (model, authorization) =
        v2_test_support::send_setting(&mut state, input(run.generation, 7), &value);
    let mut changed = offered(["default", "sonnet", "high", "on"], [5, 8, 4, 6].map(Some));
    changed.record_companion_base(Model, state.ports.settings_catalogue.as_ref().unwrap());
    let fast_input = input(run.generation, 9).input;
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                value,
                catalogue: changed.into_record(),
                mode_reason: None,
                fast: Some(FastFollowUp {
                    application: application(10),
                    input: fast_input.clone(),
                }),
            })),
        }),
    );
    let effects = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting: model,
            outcome: EffectOutcome::Applied,
        }),
    );
    assert!(effects.iter().any(|effect| matches!(effect,
        OwnerEffect::Authorize {
            work: AuthorizedWork::Setting { setting, value, input_id }, ..
        } if setting.kind == Fast && setting.change.attempt == application(10)
            && value.0 == "off" && *input_id == fast_input
    )));
}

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
