use super::*;

const INITIAL: Values = ["plan", "sonnet", "medium", "on"];
const CHANGED: Values = ["default", "haiku", "high", "off"];

fn open() -> (SessionOwnerState, SessionGeneration) {
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    let mut event = restore_reply(run);
    let OwnerEvent::Wire(SessionWireResult::Restore {
        outcome: WireOutcome::Confirmed(load),
        ..
    }) = &mut event
    else {
        panic!("restore")
    };
    load.catalogue = Arc::new(catalogue(INITIAL, [None; 4]));
    apply(&mut state, event);
    apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::RouteReady(run)),
    );
    let mut ready = host_ready(run);
    let OwnerEvent::Prepare(RestorePreparation::HostReady {
        settings, observed, ..
    }) = &mut ready
    else {
        panic!("host ready")
    };
    *settings = catalogue(INITIAL, [None; 4]).to_session_settings();
    observed.insert(
        Fast,
        SettingEvidence {
            value: ObservedSetting::Confirmed(SettingValueId("on".into())),
            cause: None,
        },
    );
    apply(&mut state, ready);
    apply(&mut state, activated(run, Ok(())));
    (state, run.generation)
}

fn take(
    state: &mut SessionOwnerState,
    generation: SessionGeneration,
    kind: ProviderSettingKind,
    number: u64,
    wanted: &str,
) -> DispatchAuthorization {
    let setting = OwnerSetting {
        kind,
        change: RunAttempt {
            generation,
            attempt: SettingApplication(uuid(number)),
        },
    };
    let auth = authorization(&command(state, request(setting, number + 100, wanted)));
    apply(
        state,
        OwnerEvent::Dispatch(DispatchResult::Taken(auth.clone())),
    );
    auth
}

fn finish(
    state: &mut SessionOwnerState,
    authorization: DispatchAuthorization,
    reply: ProviderSettingsCatalog,
    confirmed: bool,
    current: &str,
) -> Vec<OwnerEffect> {
    let value = SettingValueId(current.into());
    let catalogue = reply.into_record();
    let observation = if confirmed {
        SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
            value,
            catalogue,
            mode_reason: None,
            fast: None,
        }))
    } else {
        SettingObservation::Refused {
            current: Some(value),
            catalogue: Some(catalogue),
        }
    };
    let mut effects = apply(
        state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation,
        }),
    );
    if let Some(setting) = effects.iter().find_map(|effect| match effect {
        OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting { setting, .. }) => {
            Some(*setting)
        }
        _ => None,
    }) {
        assert!(confirmed);
        effects.extend(apply(
            state,
            OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                setting,
                outcome: EffectOutcome::Applied,
            }),
        ));
    }
    effects
}

fn refuse_fast(
    state: &mut SessionOwnerState,
    generation: SessionGeneration,
    position: Option<u64>,
) {
    let auth = take(state, generation, Fast, 2, "off");
    finish(
        state,
        auth,
        catalogue(INITIAL, [None, None, None, position]),
        false,
        "on",
    );
    assert_eq!(
        state.snapshot().settings[&Fast].cause,
        Some(ObservationCause::Refused)
    );
}

#[test]
fn model_changes_or_drops_an_unnumbered_fast_companion_during_a_refusal_hold() {
    for remove in [false, true] {
        let (mut state, generation) = open();
        refuse_fast(&mut state, generation, None);
        let auth = take(&mut state, generation, Model, 3, "haiku");
        let mut reply = catalogue(CHANGED, [None, Some(6), None, None]);
        if remove {
            reply.config_options.retain(|o| o.category != Some(Fast));
        }
        finish(&mut state, auth, reply, true, "haiku");
        let snapshot = state.snapshot();
        let expected = (!remove).then_some(FastObserved::Off);
        assert_eq!(snapshot.effective_settings().fast, expected);
        assert_eq!(snapshot.settings.contains_key(&Fast), !remove);
        assert!(snapshot.unresolved_settings.contains_key(&Fast));
    }
}

#[test]
fn reply_delivering_a_newer_report_before_the_stream_refreshes_the_hold() {
    let (mut state, generation) = open();
    refuse_fast(&mut state, generation, Some(4));
    let auth = take(&mut state, generation, Model, 3, "haiku");
    finish(
        &mut state,
        auth,
        catalogue(CHANGED, [Some(5), Some(6), Some(5), Some(5)]),
        true,
        "haiku",
    );
    let before_stream = state.snapshot();
    notify(&mut state, generation, 5, CHANGED);
    for snapshot in [before_stream, state.snapshot()] {
        assert_eq!(snapshot.unresolved_settings[&Fast].observed.0, "off");
        assert_eq!(snapshot.effective_settings().fast, Some(FastObserved::Off));
        assert_eq!(snapshot.settings[&Fast].cause, None);
    }
}

#[test]
fn refused_model_refreshes_or_removes_unnumbered_effort_without_seeding_it() {
    for remove in [false, true] {
        let (mut state, generation) = open();
        let auth = take(&mut state, generation, Model, 3, "opus");
        let mut reply = catalogue(
            ["plan", "sonnet", "high", "on"],
            [None, Some(1), None, None],
        );
        if remove {
            reply.config_options.retain(|o| o.category != Some(Effort));
        }
        finish(&mut state, auth, reply, false, "sonnet");
        assert_eq!(
            state.snapshot().effective_settings().effort.as_deref(),
            (!remove).then_some("high")
        );
        assert!(!state.cell.settings.contains_key(&Effort));
        assert!(!state.cell.settings.contains_key(&Mode));
    }
}

// The oracle uses the wire values, independent of the reducer's filtering.
// Check the actual publication as well as the owner's cached projection.
fn check_after_step(
    state: &SessionOwnerState,
    effects: &[OwnerEffect],
    expected: [Option<&str>; 4],
    uncertain: &[ProviderSettingKind],
) {
    use session_event_model::ConfigValueState;
    let snapshot = state.snapshot();
    let catalogue = snapshot.settings_catalogue.as_ref().unwrap();
    let projection = snapshot.projection.settings.as_ref().unwrap();
    let visible = snapshot.effective_settings();
    let available = |i: usize| expected[i].filter(|_| !uncertain.contains(&KINDS[i]));
    assert_eq!(visible.mode.as_deref(), available(0));
    assert_eq!(visible.model.as_deref(), available(1));
    assert_eq!(visible.effort.as_deref(), available(2));
    assert_eq!(
        visible.fast,
        available(3).map(|value| if value == "on" {
            FastObserved::On
        } else {
            FastObserved::Off
        })
    );
    assert_eq!(
        [
            projection.mode.as_deref(),
            projection.model.as_deref(),
            projection.effort.as_deref()
        ],
        [expected[0], expected[1], expected[2]]
    );
    for (kind, name) in KINDS.into_iter().zip(expected) {
        let value = name.map(|value| SettingValueId(value.into()));
        assert_eq!(catalogue.setting_value(kind), value, "catalogue {kind:?}");
        let log_value = projection
            .config
            .iter()
            .find(|option| option.id == kind.as_str())
            .map(|option| &option.value);
        assert_eq!(
            log_value,
            name.map(|value| ConfigValueState::Select(value.into()))
                .as_ref(),
            "log {kind:?}"
        );
        let evidence = value.map(|value| {
            if uncertain.contains(&kind) {
                ObservedSetting::LastConfirmed(value)
            } else {
                ObservedSetting::Confirmed(value)
            }
        });
        assert_eq!(
            snapshot.settings.get(&kind).map(|e| &e.value),
            evidence.as_ref(),
            "screen {kind:?}"
        );
    }
    for effect in effects {
        if let OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) = effect {
            for fact in facts {
                if let PublicationFact::Settings {
                    settings,
                    observed,
                    accepted,
                    ..
                } = fact
                {
                    assert_eq!(settings, projection);
                    assert_eq!(observed, &snapshot.settings);
                    assert_eq!(&accepted.as_ref().unwrap().catalogue, catalogue);
                }
            }
        }
    }
}

fn report_event(
    run: SessionGeneration,
    frame: u64,
    report: &ProviderSettingsCatalog,
) -> OwnerEvent {
    OwnerEvent::CatalogueObserved {
        run,
        update: ProviderSettingsUpdate::Ordered {
            frame,
            update: Box::new(ProviderSettingsUpdate::ConfigOptions {
                options: report.config_options.clone(),
                model_reasoning: None,
            }),
        },
    }
}

#[hegel::test(test_cases = 100)]
fn drawn_catalogue_history_keeps_every_projection_together(case: hegel::TestCase) {
    for (index, held) in KINDS.into_iter().enumerate() {
        let (mut state, generation) = open();
        let initial = INITIAL.map(Some);
        check_after_step(&state, &[], initial, &[]);
        let opening = catalogue(INITIAL, [Some(1); 4]);
        let effects = apply(&mut state, report_event(generation, 1, &opening));
        check_after_step(&state, &effects, initial, &[]);
        let auth = take(&mut state, generation, held, 2, CHANGED[index]);
        check_after_step(&state, &[], initial, &[held]);
        let effects = apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                authorization: auth,
                observation: SettingObservation::Unknown,
            }),
        );
        check_after_step(&state, &effects, initial, &[held]);
        let target = if held == Model { Effort } else { Model };
        let target_index = if target == Effort { 2 } else { 1 };
        let mut previous = initial;
        let first_reply = case.draw(gs::booleans());
        // Remove and reintroduce a companion while alternating task order.
        for turn in 0..3u64 {
            let frame = turn * 2 + 3;
            let values = if turn == 1 { INITIAL } else { CHANGED };
            let mut expected = values.map(Some);
            let mut report = catalogue(values, [Some(frame); 4]);
            if turn == 1 {
                expected[3] = None;
                report.config_options.retain(|o| o.category != Some(Fast));
            }
            let refused = case.draw(gs::booleans());
            let wanted = if refused {
                "unavailable"
            } else {
                values[target_index]
            };
            let auth = take(&mut state, generation, target, frame, wanted);
            check_after_step(&state, &[], previous, &[held, target]);
            let event = report_event(generation, frame, &report);
            report.reported_at.insert(target, frame + 1);
            let reply_first = first_reply != (turn == 1);
            if !reply_first {
                let effects = apply(&mut state, event.clone());
                check_after_step(&state, &effects, expected, &[held, target]);
            }
            let effects = finish(&mut state, auth, report, !refused, values[target_index]);
            check_after_step(&state, &effects, expected, &[held]);
            if reply_first {
                let effects = apply(&mut state, event);
                check_after_step(&state, &effects, expected, &[held]);
            }
            assert!(state.snapshot().settings_block_input);
            if let Some(value) = expected[index] {
                assert_eq!(
                    state.snapshot().unresolved_settings[&held].observed.0,
                    value
                );
            }
            previous = expected;
        }
    }
}

#[test]
fn a_companion_adjustment_requires_the_snapshot_the_setter_started_from() {
    let (mut state, generation) = open();
    refuse_fast(&mut state, generation, Some(4));
    let request = state.snapshot().settings_catalogue.unwrap();
    let auth = take(&mut state, generation, Model, 3, "haiku");
    let mut adjustment = catalogue(CHANGED, [None, Some(6), None, Some(4)]);
    adjustment.record_companion_base(Model, &request);
    finish(&mut state, auth, adjustment, true, "haiku");
    let snapshot = state.snapshot();
    assert_eq!(snapshot.effective_settings().fast, Some(FastObserved::Off));
    assert_eq!(snapshot.unresolved_settings[&Fast].observed.0, "on");
    assert_eq!(snapshot.settings[&Fast].cause, None);
    assert!(
        snapshot
            .settings_catalogue
            .unwrap()
            .companion_base
            .is_empty()
    );

    let auth = take(&mut state, generation, Effort, 7, "high");
    let mut stale = catalogue(INITIAL, [None, None, Some(8), Some(4)]);
    stale.record_companion_base(Effort, &request);
    finish(&mut state, auth, stale, false, "medium");
    let snapshot = state.snapshot();
    assert_eq!(snapshot.effective_settings().fast, Some(FastObserved::Off));
    assert_eq!(snapshot.unresolved_settings[&Fast].observed.0, "on");
    assert_eq!(
        snapshot.settings_catalogue.unwrap().fast_observed(),
        FastObserved::Off
    );
}

#[test]
fn only_a_confirmed_catalogue_supplies_the_start_of_a_later_request() {
    for confirmed in [false, true] {
        let (mut state, generation) = open();
        if confirmed {
            let auth = take(&mut state, generation, Fast, 2, "off");
            finish(
                &mut state,
                auth,
                catalogue(
                    ["plan", "sonnet", "medium", "off"],
                    [None, None, None, Some(3)],
                ),
                true,
                "off",
            );
        }
        assert!(!state.cell.settings.contains_key(&Model));
        let auth = take(&mut state, generation, Model, 4, "haiku");
        apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                authorization: auth,
                observation: SettingObservation::Unknown,
            }),
        );
        let snapshot = state.snapshot();
        assert_eq!(
            snapshot.unresolved_settings[&Model].observed.0,
            if confirmed { "sonnet" } else { "" }
        );
        assert_eq!(
            snapshot.last_known_settings().model.as_deref(),
            Some("sonnet")
        );
        assert!(snapshot.settings_block_input);
    }
}
