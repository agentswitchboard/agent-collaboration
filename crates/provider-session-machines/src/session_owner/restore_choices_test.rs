use super::*;
use crate::{
    ProviderConfigOption, ProviderConfigValue, ProviderSettingChoice, ProviderSettingsCatalogRecord,
};
use hegel::generators as gs;

fn catalogue(fast: bool, effort: &str) -> Arc<ProviderSettingsCatalog> {
    let option = |kind, value: &str| ProviderConfigOption {
        id: format!("{kind:?}"),
        name: format!("{kind:?}"),
        category: Some(kind),
        current_value: ProviderConfigValue::Select(value.into()),
        choices: vec![ProviderSettingChoice {
            value: value.into(),
            label: value.into(),
        }],
    };
    Arc::new(ProviderSettingsCatalog::from_record(
        ProviderSettingsCatalogRecord {
            config_options: vec![
                option(ProviderSettingKind::Model, "gemini-4-hydrogen"),
                option(ProviderSettingKind::Effort, effort),
                ProviderConfigOption {
                    id: "fast".into(),
                    name: "Fast".into(),
                    category: Some(ProviderSettingKind::Fast),
                    current_value: ProviderConfigValue::Boolean(fast),
                    choices: Vec::new(),
                },
            ],
            ..Default::default()
        },
    ))
}

fn begin(state: &mut SessionOwnerState) -> (RunAttempt<LoadAttempt>, OwnerSetting) {
    let run = start_restore(state, 1);
    let setup = apply(
        state,
        OwnerEvent::Store(SessionStoreResult::RestoreSetup {
            run,
            wanted: BTreeMap::from([
                (
                    ProviderSettingKind::Model,
                    SettingValueId("gemini-4-hydrogen".into()),
                ),
                (ProviderSettingKind::Effort, SettingValueId("low".into())),
            ]),
            outcome: EffectOutcome::Applied,
        }),
    );
    assert!(
        setup.contains(&OwnerEffect::Wire(SessionWireRequest::Restore {
            run,
            via: RestoreVia::Load
        }))
    );
    let effects = apply(
        state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run,
            replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                catalogue: catalogue(false, "high"),
                mode: RestoredMode::Observed,
                choices: switchboard_harness_contracts::RestoreChoices {
                    model: Some((
                        SettingApplication(uuid(2)),
                        SettingValueId("gemini-4-hydrogen".into()),
                    )),
                    effort: Some((SettingApplication(uuid(3)), SettingValueId("low".into()))),
                    fast_after_change: Some(SettingApplication(uuid(4))),
                },
                router_auto_requested: false,
                fast_on: None,
            }),
        }),
    );
    (
        run,
        selection(&effects, ProviderSettingKind::Model, "gemini-4-hydrogen"),
    )
}

fn selection(effects: &[OwnerEffect], kind: ProviderSettingKind, wanted: &str) -> OwnerSetting {
    effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreSelection { setting, value, .. })
                if setting.kind == kind && value.0 == wanted =>
            {
                Some(*setting)
            }
            _ => None,
        })
        .expect("exact restore request")
}

fn reply(run: RunAttempt<LoadAttempt>, setting: OwnerSetting, fast: bool) -> OwnerEvent {
    OwnerEvent::Wire(SessionWireResult::RestoreSelection {
        run,
        setting,
        outcome: RestoreModeOutcome::Confirmed(SettingValueId(
            if setting.kind == ProviderSettingKind::Model {
                "gemini-4-hydrogen"
            } else {
                "low"
            }
            .into(),
        )),
        catalogue: Some(catalogue(fast, "low")),
    })
}

#[test]
fn effort_and_fast_are_planned_from_the_preceding_readback() {
    let mut state = fresh();
    state.cell.keep_fast_off = true;
    let (run, model) = begin(&mut state);
    let effects = apply(&mut state, reply(run, model, true));
    let effort = selection(&effects, ProviderSettingKind::Effort, "low");
    let effects = apply(&mut state, reply(run, effort, true));
    assert!(effects.iter().any(|e|matches!(e,OwnerEffect::Wire(SessionWireRequest::RestoreFastOff{setting,catalogue,..})
      if setting.change.attempt==SettingApplication(uuid(4)) && catalogue.fast_observed()==crate::FastObserved::On)));
}

#[hegel::test(seed=Some(241212),test_cases=300)]
fn expired_selection_releases_only_its_exact_fence(case: hegel::TestCase) {
    let wrong = SettingApplication(uuid(
        case.draw(gs::integers::<u64>().min_value(10).max_value(100000)),
    ));
    for expire_model in [true, false] {
        let mut state = fresh();
        let (run, model) = begin(&mut state);
        let (setting, expiry) = if expire_model {
            (model, OwnerDeadline::RestoreModel(run))
        } else {
            let effects = apply(&mut state, reply(run, model, false));
            (
                selection(&effects, ProviderSettingKind::Effort, "low"),
                OwnerDeadline::RestoreEffort(run),
            )
        };
        let mut stale = setting;
        stale.change.attempt = wrong;
        assert!(decide(&state, reply(run, stale, false)).is_err());
        deadline(&mut state, expiry);
        assert_eq!(
            state.ports.restore_setting_fences[&setting.kind],
            (run, setting)
        );
        assert!(decide(&state, reply(run, stale, false)).is_err());
        if case.draw(gs::booleans()) {
            apply(&mut state, reply(run, setting, true));
            finish_preparation(&mut state, run);
        } else {
            finish_preparation(&mut state, run);
            apply(&mut state, reply(run, setting, true));
        }
        assert!(
            !state
                .ports
                .restore_setting_fences
                .contains_key(&setting.kind)
        );
        assert_eq!(state.snapshot().settings[&setting.kind].cause, None);
        assert!(matches!(
            state.snapshot().settings[&setting.kind].value,
            ObservedSetting::Confirmed(_)
        ));
        assert!(!state.snapshot().not_restored.contains_key(&setting.kind));
        assert!(decide(&state, reply(run, setting, false)).is_err());
    }
}

#[test]
fn late_model_confirms_only_itself_without_a_new_fast_request() {
    let mut state = fresh();
    command(
        &mut state,
        SessionOwnerCommand::SeedKeepFastOff {
            attempt: SettingApplication(uuid(71)),
        },
    );
    let (run, model) = begin(&mut state);
    deadline(&mut state, OwnerDeadline::RestoreModel(run));
    apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::RouteReady(run)),
    );
    apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::HostReady {
            run,
            capabilities: Default::default(),
            settings: session_event_model::SessionSettings {
                mode: Some("plan".into()),
                ..Default::default()
            },
            observed: BTreeMap::from([(
                ProviderSettingKind::Fast,
                SettingEvidence {
                    value: ObservedSetting::Confirmed(SettingValueId("off".into())),
                    cause: None,
                },
            )]),
        }),
    );
    apply(&mut state, activated(run, Ok(())));
    assert_eq!(
        state.snapshot().not_restored[&ProviderSettingKind::Model].cause,
        ObservationCause::NoAnswer
    );
    let late = reply(run, model, true);
    let effects = apply(&mut state, late);
    assert!(!effects.iter().any(|e| matches!(
        e,
        OwnerEffect::Wire(_) | OwnerEffect::Authorize { .. } | OwnerEffect::Reply(_)
    )));
    let snapshot = state.snapshot();
    assert!(snapshot.keep_fast_off);
    assert!(
        !snapshot
            .not_restored
            .contains_key(&ProviderSettingKind::Model)
    );
    for (kind, previous, wanted) in [
        (ProviderSettingKind::Effort, "high", "low"),
        (ProviderSettingKind::Fast, "off", "off"),
    ] {
        assert_eq!(
            snapshot.settings[&kind].value,
            ObservedSetting::LastConfirmed(SettingValueId(previous.into()))
        );
        assert_eq!(
            snapshot.settings[&kind].cause,
            Some(ObservationCause::Unconfirmed)
        );
        assert_eq!(snapshot.not_restored[&kind].wanted.0, wanted);
    }
    assert_eq!(
        snapshot.settings[&ProviderSettingKind::Mode].value,
        ObservedSetting::Confirmed(SettingValueId("plan".into()))
    );
}
