use super::{
    tests::{
        apply, authorization, command, finish_preparation, fresh, input, open_wire, restore_live,
        uuid,
    },
    v2_test_support::{assert_refusal, prompt_command, usable_prompt},
    *,
};
use crate::session_setting_machine::{SessionSetting, SessionSettingRefusal, UnresolvedCause};

fn seed(kind: ProviderSettingKind, cause: UnresolvedCause) -> SessionOwnerCommand {
    SessionOwnerCommand::SeedSettingHold {
        kind,
        cause,
        observed: SettingValueId("previous".into()),
        attempt: SettingApplication(uuid(11)),
        requested: None,
    }
}

fn assert_held(state: &SessionOwnerState, generation: SessionGeneration) {
    assert!(state.snapshot().settings_block_input);
    assert_refusal(
        state,
        prompt_command(&input(generation, 20), PromptAdmission::Direct),
        SessionOwnerRefusal::SettingsUnresolved,
    );
}

#[test]
fn definite_hold_survives_failed_restore_and_accept_keeps_observed_value() {
    let mut state = fresh();
    let kind = ProviderSettingKind::Model;
    let hold = seed(kind, UnresolvedCause::DefiniteFailure);
    let effects = command(&mut state, hold.clone());
    assert!(!effects.iter().any(|e| matches!(
        e,
        OwnerEffect::Wire(_) | OwnerEffect::Store(_) | OwnerEffect::Authorize { .. }
    )));
    let failed = open_wire(&mut state, 1);
    assert_refusal(&state, hold.clone(), SessionOwnerRefusal::GenerationChanged);
    apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run: failed,
            outcome: WireOutcome::Refused,
            replay: None,
        }),
    );
    let generation = restore_live(&mut state, 2).generation;
    assert_refusal(&state, hold, SessionOwnerRefusal::GenerationChanged);
    assert!(!state.snapshot().settings_block_input);
    assert!(state.snapshot().applied_setting_seeds.contains(&uuid(11)));
    usable_prompt(&mut state, &input(generation, 20), PromptAdmission::Direct);
    assert_eq!(
        state.snapshot().unresolved_settings[&kind],
        UnresolvedSettingSnapshot {
            cause: UnresolvedCause::DefiniteFailure,
            observed: SettingValueId("previous".into()),
        }
    );
    command(
        &mut state,
        SessionOwnerCommand::AcceptSettings { generation },
    );
    assert_eq!(
        state.cell.settings[&kind],
        SessionSetting::Current {
            value: SettingValueId("previous".into())
        }
    );
    assert!(state.snapshot().unresolved_settings.is_empty());
    usable_prompt(&mut state, &input(generation, 22), PromptAdmission::Direct);
}

#[test]
fn unknown_fast_hold_overlaps_restore_fast_off_until_explicit_change() {
    let mut state = fresh();
    let kind = ProviderSettingKind::Fast;
    command(
        &mut state,
        SessionOwnerCommand::SeedKeepFastOff {
            attempt: SettingApplication(uuid(12)),
        },
    );
    assert!(state.snapshot().keep_fast_off);
    command(&mut state, seed(kind, UnresolvedCause::OutcomeUnknown));
    let failed = open_wire(&mut state, 1);
    apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::RestoreFailed {
            run: failed,
            failure: RestoreFailure::NoAnswer,
        }),
    );
    assert!(state.snapshot().settings_block_input);
    let run = open_wire(&mut state, 2);
    let generation = run.generation;
    let effects = apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run,
            replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                catalogue: Arc::default(),
                router_auto_requested: false,
                mode: RestoredMode::Observed,
                choices: Default::default(),
                fast_on: Some(SettingApplication(uuid(3))),
            }),
        }),
    );
    let fast = effects
        .into_iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff { setting, .. }) => Some(setting),
            _ => None,
        })
        .expect("fast reapplication");
    apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::FastOff {
            run,
            setting: fast,
            observation: SettingEvidence {
                value: ObservedSetting::Unknown,
                cause: Some(ObservationCause::NoAnswer),
            },
            catalogue: None,
        }),
    );
    finish_preparation(&mut state, run);
    assert_held(&state, generation);
    assert_refusal(
        &state,
        SessionOwnerCommand::AcceptSettings { generation },
        SessionOwnerRefusal::Cell(state_machine_core::TransitionError::Domain(
            SessionCellRefusal::Setting(SessionSettingRefusal::OutcomeUnknown),
        )),
    );
    let setting = OwnerSetting {
        kind,
        change: RunAttempt {
            generation,
            attempt: SettingApplication(uuid(4)),
        },
    };
    let value = SettingValueId("off".into());
    let offer = authorization(&command(
        &mut state,
        SessionOwnerCommand::Set {
            input: input(generation, 4).input,
            setting,
            value: value.clone(),
            expected_model: None,
        },
    ));
    assert_eq!(
        state.snapshot().unresolved_settings[&kind],
        UnresolvedSettingSnapshot {
            cause: UnresolvedCause::OutcomeUnknown,
            observed: SettingValueId("previous".into()),
        }
    );
    assert_eq!(
        state.snapshot().in_flight_settings[&kind],
        InFlightSettingSnapshot {
            application: setting.change.attempt,
            observed: SettingValueId("previous".into())
        }
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(offer.clone())),
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: offer,
            observation: SettingObservation::Applied(value),
        }),
    );
    apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting,
            save: SettingSave::NothingToSave,
        }),
    );
    assert!(state.snapshot().unresolved_settings.is_empty());
    usable_prompt(&mut state, &input(generation, 5), PromptAdmission::Direct);
}

#[test]
fn companion_fast_change_is_visible_even_without_its_own_caller() {
    let mut state = fresh();
    let keep = SessionOwnerCommand::SeedKeepFastOff {
        attempt: SettingApplication(uuid(10)),
    };
    command(&mut state, keep.clone());
    let generation = restore_live(&mut state, 1).generation;
    assert_refusal(&state, keep, SessionOwnerRefusal::GenerationChanged);
    let value = SettingValueId("second".into());
    let (model, change) = v2_test_support::send_setting(&mut state, input(generation, 2), &value);
    let fast = SettingApplication(uuid(3));
    let effects = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: change,
            observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                value,
                catalogue: Arc::default(),
                mode_reason: None,
                fast: FastReadback::On {
                    application: fast,
                    input: input(generation, 3).input,
                },
            })),
        }),
    );
    assert!(effects.iter().any(|effect| matches!(effect,
        OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting{setting,value})
        if *setting==model && value.0=="second")));
    let effects = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting: model,
            save: SettingSave::Saved,
        }),
    );
    assert!(effects.iter().any(|effect|matches!(effect,
        OwnerEffect::Authorize {work:AuthorizedWork::Setting{setting,origin:SettingOrigin::KeepFastOffAfterModel,..},..}
        if setting.kind == ProviderSettingKind::Fast && setting.change.attempt == fast)));
    let snapshot = state.snapshot();
    assert!(snapshot.unresolved_settings.is_empty());
    assert_eq!(
        snapshot.in_flight_settings,
        BTreeMap::from([(
            ProviderSettingKind::Fast,
            InFlightSettingSnapshot {
                application: fast,
                observed: SettingValueId(String::new())
            }
        )])
    );
}

#[test]
fn closing_refuses_both_recovery_seeds() {
    let mut state = fresh();
    let generation = restore_live(&mut state, 1).generation;
    command(
        &mut state,
        SessionOwnerCommand::Close {
            generation,
            attempt: CloseAttempt(uuid(2)),
        },
    );
    assert!(matches!(
        state.lifecycle(),
        SessionLifecycle::Closing { .. }
    ));
    for request in [
        seed(ProviderSettingKind::Fast, UnresolvedCause::OutcomeUnknown),
        SessionOwnerCommand::SeedKeepFastOff {
            attempt: SettingApplication(uuid(3)),
        },
    ] {
        assert_refusal(&state, request, SessionOwnerRefusal::GenerationChanged);
    }
}

pub(super) fn apply_confirmed_model(
    state: &mut SessionOwnerState,
    with_fast: bool,
) -> OwnerSetting {
    let generation = restore_live(state, 1).generation;
    let value = SettingValueId("second".into());
    let (setting, authorization) =
        v2_test_support::send_setting(state, input(generation, 2), &value);
    let fast = if with_fast {
        FastReadback::On {
            application: SettingApplication(uuid(3)),
            input: input(generation, 3).input,
        }
    } else {
        FastReadback::Off
    };
    let effects = apply(
        state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                value: value.clone(),
                catalogue: Arc::default(),
                mode_reason: None,
                fast,
            })),
        }),
    );
    assert!(effects.contains(&OwnerEffect::Store(
        SessionStoreRequest::RecordConfirmedSetting { setting, value }
    )));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, OwnerEffect::Reply(_)))
    );
    setting
}

#[test]
fn model_save_survives_both_plain_and_companion_fast_replies() {
    for save in [
        SettingSave::Saved,
        SettingSave::NothingToSave,
        SettingSave::Unconfirmed(SettingSavePending::Database),
        SettingSave::NotSaved(SettingSaveRefusal::MissingRecord),
        SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
    ] {
        for with_fast in [false, true] {
            let mut state = fresh();
            if with_fast {
                command(
                    &mut state,
                    SessionOwnerCommand::SeedKeepFastOff {
                        attempt: SettingApplication(uuid(10)),
                    },
                );
            }
            let setting = apply_confirmed_model(&mut state, with_fast);
            let effects = apply(
                &mut state,
                OwnerEvent::Store(SessionStoreResult::ConfirmedSetting { setting, save }),
            );
            if !with_fast {
                v2_test_support::check_setting_reply(
                    &effects,
                    setting,
                    RemoteEffect::Applied,
                    save,
                );
                continue;
            }
            let key = authorization(&effects);
            apply(
                &mut state,
                OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
            );
            let replied = apply(
                &mut state,
                OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                    authorization: key,
                    observation: SettingObservation::AppliedWithReadback(Box::new(
                        SettingReadback {
                            value: SettingValueId("off".into()),
                            catalogue: Arc::default(),
                            mode_reason: None,
                            fast: FastReadback::Off,
                        },
                    )),
                }),
            );
            assert!(
                replied.contains(&OwnerEffect::Reply(SessionOwnerReply::ModelFastFinished {
                    setting,
                    fast: ModelFastOutcome::ConfirmedOff,
                    save,
                }))
            );
        }
    }
}

#[test]
fn store_deadline_or_retirement_never_confirms_a_pending_model_save() {
    for retire in [false, true] {
        let mut state = fresh();
        if retire {
            command(
                &mut state,
                SessionOwnerCommand::SeedKeepFastOff {
                    attempt: SettingApplication(uuid(10)),
                },
            );
        }
        let setting = apply_confirmed_model(&mut state, retire);
        let event = if retire {
            OwnerEvent::RunLost(setting.change.generation)
        } else {
            OwnerEvent::Deadline(OwnerDeadline::SettingStore(setting))
        };
        let effects = apply(&mut state, event);
        v2_test_support::check_setting_reply(
            &effects,
            setting,
            RemoteEffect::Applied,
            SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
        );
        super::tests::assert_late(
            &state,
            OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                setting,
                save: SettingSave::Saved,
            }),
        );
    }
}

#[test]
fn repeated_turn_choice_retries_a_missing_save_once_even_when_reuse_is_allowed() {
    for missing in [
        SettingSave::NotSaved(SettingSaveRefusal::MissingRecord),
        SettingSave::Unconfirmed(SettingSavePending::AwaitingReceipt),
    ] {
        for reuse_confirmed in [true, false] {
            let mut state = fresh();
            let setting = apply_confirmed_model(&mut state, false);
            apply(
                &mut state,
                OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                    setting,
                    save: missing,
                }),
            );
            let generation = setting.change.generation;
            let value = SettingValueId("second".into());
            for number in [4, 5] {
                let repeated = OwnerSetting {
                    kind: ProviderSettingKind::Model,
                    change: RunAttempt {
                        generation,
                        attempt: SettingApplication(uuid(number)),
                    },
                };
                let effects = command(
                    &mut state,
                    SessionOwnerCommand::SetInContext {
                        setting: repeated,
                        input: input(generation, number).input,
                        value: value.clone(),
                        expected_model: None,
                        reuse_confirmed,
                    },
                );
                let answered = if number == 5 && reuse_confirmed {
                    assert!(
                        !effects
                            .iter()
                            .any(|effect| matches!(effect, OwnerEffect::Authorize { .. }))
                    );
                    effects
                } else {
                    let key = authorization(&effects);
                    apply(
                        &mut state,
                        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
                    );
                    apply(
                        &mut state,
                        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
                            authorization: key,
                            observation: SettingObservation::Applied(value.clone()),
                        }),
                    )
                };
                if number == 4 {
                    assert!(answered.contains(&OwnerEffect::Store(
                        SessionStoreRequest::RecordConfirmedSetting {
                            setting: repeated,
                            value: value.clone()
                        }
                    )));
                    let saved = apply(
                        &mut state,
                        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
                            setting: repeated,
                            save: SettingSave::Saved,
                        }),
                    );
                    v2_test_support::check_setting_reply(
                        &saved,
                        repeated,
                        RemoteEffect::Applied,
                        SettingSave::Saved,
                    );
                } else {
                    assert!(
                        !answered
                            .iter()
                            .any(|effect| matches!(effect, OwnerEffect::Store(_)))
                    );
                    v2_test_support::check_setting_reply(
                        &answered,
                        repeated,
                        RemoteEffect::Applied,
                        SettingSave::NothingToSave,
                    );
                }
            }
        }
    }
}
