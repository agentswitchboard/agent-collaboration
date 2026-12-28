use super::*;
use crate::FastObserved;
use crate::provider_settings_catalog::{
    ProviderConfigOption, ProviderConfigValue, ProviderSettingsUpdate,
};
use crate::session_setting_machine::SessionSetting;
use ProviderSettingKind::{Effort, Fast, Mode, Model};
use hegel::generators as gs;
use reach_test_support::ReachTracker;

const KINDS: [ProviderSettingKind; 4] = [Mode, Model, Effort, Fast];
type Values = [&'static str; 4];
const OPEN: Values = ["plan", "sonnet", "high", "on"];
const UPDATE: Values = ["plan", "haiku", "default", "on"];

fn catalogue(values: Values, frames: [Option<u64>; 4]) -> ProviderSettingsCatalog {
    let mut catalogue = ProviderSettingsCatalog::default();
    for ((kind, value), frame) in KINDS.into_iter().zip(values).zip(frames) {
        catalogue.config_options.push(ProviderConfigOption {
            category: Some(kind),
            current_value: ProviderConfigValue::Select(value.into()),
            choices: vec![],
            id: kind.as_str().into(),
            name: kind.as_str().into(),
        });
        if let Some(frame) = frame {
            catalogue.reported_at.insert(kind, frame);
        }
    }
    catalogue
}

fn notify(state: &mut SessionOwnerState, run: SessionGeneration, frame: u64, values: Values) {
    apply(
        state,
        OwnerEvent::CatalogueObserved {
            run,
            update: ProviderSettingsUpdate::Ordered {
                frame,
                update: Box::new(ProviderSettingsUpdate::ConfigOptions {
                    options: catalogue(values, [None; 4]).config_options.clone(),
                    model_reasoning: None,
                }),
            },
        },
    );
}

fn answer(auth: DispatchAuthorization, reply: ProviderSettingsCatalog) -> OwnerEvent {
    OwnerEvent::Dispatch(DispatchResult::SettingFinished {
        authorization: auth,
        observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
            value: SettingValueId("default".into()),
            catalogue: reply.into_record(),
            mode_reason: None,
            fast: None,
        })),
    })
}

fn request(setting: OwnerSetting, number: u64, value: &str) -> SessionOwnerCommand {
    SessionOwnerCommand::Set {
        setting,
        input: input(setting.change.generation, number).input,
        value: SettingValueId(value.into()),
        expected_model: None,
    }
}

fn start(
    state: &mut SessionOwnerState,
    setting: OwnerSetting,
    number: u64,
) -> DispatchAuthorization {
    let auth = authorization(&command(state, request(setting, number, "default")));
    apply(
        state,
        OwnerEvent::Dispatch(DispatchResult::Taken(auth.clone())),
    );
    auth
}

// Independent oracle folds the agent's frames in wire order. Only a successful
// explicit mode command can write the mode. A lost command keeps its hold.
struct Reports {
    values: Values,
    saved: Option<&'static str>,
    held: Option<ProviderSettingKind>,
}

impl Reports {
    fn check(&self, state: &SessionOwnerState, writes: &[String]) {
        let snapshot = state.snapshot();
        let capabilities = snapshot.effective_settings();
        let actual = snapshot.settings_catalogue.as_ref().unwrap();
        let projected = snapshot.projection.settings.as_ref().unwrap();
        assert_eq!(writes.last().map(String::as_str), self.saved);
        assert_eq!(snapshot.settings_block_input, self.held.is_some());
        for (kind, text) in KINDS.into_iter().zip(self.values) {
            let value = SettingValueId(text.into());
            assert_eq!(
                actual.setting_value(kind),
                Some(value.clone()),
                "catalogue {kind:?}"
            );
            let evidence = if self.held == Some(kind) {
                ObservedSetting::LastConfirmed(value.clone())
            } else {
                ObservedSetting::Confirmed(value.clone())
            };
            assert_eq!(
                snapshot.settings[&kind].value, evidence,
                "observed {kind:?}"
            );
            let cell = match &state.cell.settings[&kind] {
                SessionSetting::Current { value } => value,
                SessionSetting::Unresolved { observed, .. }
                | SessionSetting::Changing { observed, .. } => observed,
            };
            assert_eq!(cell, &value, "cell {kind:?}");
        }
        assert_eq!(projected.mode.as_deref(), Some(self.values[0]));
        assert_eq!(projected.model.as_deref(), Some(self.values[1]));
        assert_eq!(projected.effort.as_deref(), Some(self.values[2]));
        assert_eq!(
            capabilities.mode.as_deref(),
            (self.held != Some(Mode)).then_some(self.values[0])
        );
        assert_eq!(capabilities.model.as_deref(), Some(self.values[1]));
        assert_eq!(capabilities.effort.as_deref(), Some(self.values[2]));
        assert_eq!(
            capabilities.fast,
            Some(if self.values[3] == "off" {
                FastObserved::Off
            } else {
                FastObserved::On
            })
        );
    }
}

fn restore(
    state: &mut SessionOwnerState,
    serial: u64,
    newer: bool,
    outcome: RestoreModeOutcome,
) -> SessionGeneration {
    let run = open_wire(state, serial);
    let mode = SettingApplication(uuid(serial + 1));
    let fast = SettingApplication(uuid(serial + 2));
    let mut event = restore_reply(run);
    let OwnerEvent::Wire(SessionWireResult::Restore {
        outcome: WireOutcome::Confirmed(load),
        ..
    }) = &mut event
    else {
        panic!("load")
    };
    load.catalogue = Arc::new(catalogue(OPEN, [None; 4]));
    load.fast_on = Some(fast);
    load.mode = RestoredMode::Reapply {
        application: mode,
        value: SettingValueId("default".into()),
    };
    let effects = apply(state, event);
    let mode_setting = effects
        .into_iter()
        .find_map(|e| match e {
            OwnerEffect::Wire(SessionWireRequest::RestoreMode { setting, .. }) => Some(setting),
            _ => None,
        })
        .expect("mode reapply");
    let mut values = UPDATE;
    if !newer {
        values[0] = "default";
    }
    let mode_reply = catalogue(
        values,
        [Some(if newer { 2 } else { 3 }), Some(2), Some(2), Some(2)],
    );
    let effects = apply(
        state,
        OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run,
            setting: mode_setting,
            outcome,
            catalogue: Some(Arc::new(mode_reply)),
        }),
    );
    let fast_setting = effects
        .into_iter()
        .find_map(|e| match e {
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff { setting, .. }) => Some(setting),
            _ => None,
        })
        .expect("fast reapply");
    let effects = apply(
        state,
        OwnerEvent::Prepare(RestorePreparation::FastOff {
            run,
            setting: fast_setting,
            observation: SettingEvidence {
                value: ObservedSetting::Confirmed(SettingValueId("off".into())),
                cause: None,
            },
            catalogue: Some(Arc::new(catalogue(
                [
                    "default",
                    "sonnet",
                    "high",
                    if newer { "on" } else { "off" },
                ],
                [None, None, None, Some(5)],
            ))),
        }),
    );
    let prepared = effects
        .into_iter()
        .find_map(|e| match e {
            OwnerEffect::PrepareHost { catalogue, .. } => Some(catalogue),
            _ => None,
        })
        .expect("prepare merged catalogue");
    apply(
        state,
        OwnerEvent::Prepare(RestorePreparation::RouteReady(run)),
    );
    let mut ready = host_ready(run);
    let OwnerEvent::Prepare(RestorePreparation::HostReady { settings, .. }) = &mut ready else {
        panic!("ready")
    };
    *settings = prepared.to_session_settings();
    apply(state, ready);
    apply(state, activated(run, Ok(())));
    run.generation
}

#[test]
fn restoring_fast_preserves_the_reason_for_an_unchanged_mode() {
    let mut state = fresh();
    command(
        &mut state,
        SessionOwnerCommand::SeedKeepFastOff {
            attempt: SettingApplication(uuid(88)),
        },
    );
    restore(
        &mut state,
        100,
        true,
        RestoreModeOutcome::ReportedOther(SettingValueId("plan".into())),
    );
    assert_eq!(
        state.snapshot().settings[&Mode].cause,
        Some(ObservationCause::ReportedOther)
    );
}

#[test]
fn settings_history_across_restore_and_overlapping_changes() {
    let mut reached = ReachTracker::new(&[
        "restore",
        "reconnect",
        "overlap",
        "saved",
        "refused_fast",
        "late_numbered",
        "late_unnumbered",
        "lost",
        "update_first",
        "reply_first",
    ]);
    hegel::Hegel::new(|case| run_history(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(100))
        .run();
    eprintln!("Settings reach {reached:?}");
    reached.assert_all_reached();
}

fn run_history(case: &hegel::TestCase, reached: &mut ReachTracker) {
    let mut delayed = None;
    let mut writes = Vec::new();
    let mut reports = Reports {
        values: OPEN,
        saved: None,
        held: None,
    };
    for serial in [100, 200] {
        let address = OwnerAddress {
            incarnation: OwnerIncarnation(uuid(serial + 40)),
            connection_epoch: ConnectionEpoch(uuid(serial + 41)),
        };
        let mut state = SessionOwnerState::new(address);
        command(
            &mut state,
            SessionOwnerCommand::SeedKeepFastOff {
                attempt: SettingApplication(uuid(serial + 42)),
            },
        );
        let newer = case.draw(gs::booleans());
        let generation = restore(
            &mut state,
            serial,
            newer,
            RestoreModeOutcome::Confirmed(SettingValueId("default".into())),
        );
        reports.values = if newer {
            UPDATE
        } else {
            ["default", "haiku", "default", "off"]
        };
        reports.held = None;
        if let Some(previous) = delayed.take() {
            assert!(
                state.decide(previous).is_err(),
                "retired connection cannot supply settings"
            );
        }
        delayed = Some(OwnerMailboxEvent {
            owner: address,
            event: OwnerEvent::CatalogueObserved {
                run: generation,
                update: ProviderSettingsUpdate::Ordered {
                    frame: 1000,
                    update: Box::new(ProviderSettingsUpdate::CurrentMode("obsolete".into())),
                },
            },
        });
        reports.check(&state, &writes);
        reached.mark(if serial == 100 {
            "restore"
        } else {
            "reconnect"
        });
        let setting = |kind, offset| OwnerSetting {
            kind,
            change: RunAttempt {
                generation,
                attempt: SettingApplication(uuid(serial + offset)),
            },
        };
        let mode = setting(Mode, 3);
        let auth = start(&mut state, mode, serial + 4);
        let fast = setting(Fast, 5);
        let queued = command(&mut state, request(fast, serial + 6, "on"));
        assert!(matches!(
            queued.as_slice(),
            [OwnerEffect::SettingQueued { .. }]
        ));
        reached.mark("overlap");
        let answer_first = case.draw(gs::booleans());
        let frame = if answer_first { 7 } else { 9 };
        reached.mark(if answer_first {
            "reply_first"
        } else {
            "update_first"
        });
        notify(&mut state, generation, 8, UPDATE);
        reports.values = UPDATE;
        if !answer_first {
            reports.values[0] = "default";
        }
        let reply = catalogue(
            ["default", "sonnet", "high", "off"],
            [Some(frame), Some(2), Some(2), Some(5)],
        );
        let effects = apply(&mut state, answer(auth, reply));
        for effect in effects {
            if let OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting {
                setting,
                value,
            }) = effect
            {
                assert_eq!(setting, mode);
                writes.push(value.0);
            }
        }
        reports.saved = Some("default");
        assert_eq!(writes.len(), usize::from(serial == 200) + 1);
        reached.mark("saved");
        let next = apply(
            &mut state,
            OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                setting: mode,
                outcome: EffectOutcome::Applied,
            }),
        );
        let auth = authorization(&next);
        apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::Taken(auth.clone())),
        );
        let mut values = reports.values;
        values[3] = "off";
        let refused = catalogue(values, [Some(frame.max(8)), Some(8), Some(8), Some(10)]);
        notify(&mut state, generation, 11, UPDATE);
        reports.values = UPDATE;
        let effects = apply(
            &mut state,
            OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                authorization: auth,
                observation: SettingObservation::Refused {
                    current: Some(SettingValueId("off".into())),
                    catalogue: Some(refused.into_record()),
                },
            }),
        );
        assert!(effects.iter().any(|effect| {
            matches!(effect, OwnerEffect::Reply(SessionOwnerReply::SettingFinished {
                remote: RemoteEffect::None, setting, ..
            }) if *setting == fast)
        }));
        reports.check(&state, &writes);
        reached.mark("refused_fast");
        let mode = setting(Mode, 7);
        let auth = start(&mut state, mode, serial + 8);
        deadline(&mut state, OwnerDeadline::SettingWire(mode));
        reports.held = Some(Mode);
        let mut changed = UPDATE;
        changed[0] = "ask";
        notify(&mut state, generation, 14, changed);
        reports.values = changed;
        reports.check(&state, &writes);
        if case.draw(gs::booleans()) {
            let numbered = case.draw(gs::booleans());
            let reply = catalogue(
                ["default", "sonnet", "high", "off"],
                [numbered.then_some(12), None, None, None],
            );
            let effects = apply(&mut state, answer(auth, reply));
            assert!(!effects.iter().any(|e| matches!(e, OwnerEffect::Store(_))));
            reached.mark(if numbered {
                "late_numbered"
            } else {
                "late_unnumbered"
            });
        } else {
            reached.mark("lost");
        }
        reports.check(&state, &writes);
        apply(&mut state, OwnerEvent::ConnectionLost);
    }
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
        snapshot.effective_settings().model.as_deref(),
        Some("haiku")
    );
    assert_eq!(snapshot.unresolved_settings[&Fast].observed.0, "on");
    assert_eq!(
        snapshot.settings[&Fast].value,
        ObservedSetting::Confirmed(SettingValueId("on".into()))
    );
}
