use super::*;

fn observe_plan_in_live_run(state: &mut SessionOwnerState, generation: SessionGeneration) {
    apply(
        state,
        OwnerEvent::Stream {
            run: generation,
            expected_turn: None,
            event: session_event_model::SessionEvent::SettingsChanged {
                settings: session_event_model::SessionSettings {
                    mode: Some("plan".to_owned()),
                    ..Default::default()
                },
            },
        },
    );
    assert_eq!(
        state
            .snapshot()
            .projection
            .settings
            .expect("successor settings")
            .mode
            .as_deref(),
        Some("plan")
    );
}

#[test]
fn an_ended_runs_live_settings_update_changes_nothing_of_the_newer_run() {
    let mut state = fresh();
    let ended = restore_live(&mut state, 1);
    let lost = apply(&mut state, OwnerEvent::RunLost(ended.generation));
    assert!(lost.contains(&OwnerEffect::RetireRoute(
        ended.generation,
        RouteRetirement::RunLost
    )));
    let newer = restore_live(&mut state, 2);
    observe_plan_in_live_run(&mut state, newer.generation);
    let current = state.snapshot();

    assert_late(
        &state,
        OwnerEvent::Stream {
            run: ended.generation,
            expected_turn: None,
            event: session_event_model::SessionEvent::SettingsChanged {
                settings: session_event_model::SessionSettings {
                    mode: Some("auto".to_owned()),
                    ..Default::default()
                },
            },
        },
    );
    assert_eq!(state.snapshot(), current);
}

#[test]
fn an_ended_runs_returned_catalog_never_replaces_the_newer_runs() {
    let mut state = fresh();
    let ended = restore_live(&mut state, 1);
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: ended.generation,
            attempt: SettingApplication(uuid(2)),
        },
        kind: ProviderSettingKind::Mode,
    };
    let authorization = setting_authorized(&mut state, setting, 2);
    apply(&mut state, OwnerEvent::RunLost(ended.generation));
    let newer = restore_live(&mut state, 3);
    observe_plan_in_live_run(&mut state, newer.generation);
    let current = state.snapshot();

    let effects = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::Applied(SettingValueId("default".to_owned())),
        }),
    );
    assert!(
        effects.is_empty(),
        "a retired setting reply has no remaining effects"
    );
    assert_eq!(state.snapshot(), current);
}

#[test]
fn queued_explicit_settings_wait_for_confirmed_storage_and_cancel_known_unsent() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let mode = |number| OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(number)),
        },
        kind: ProviderSettingKind::Mode,
    };
    let (first, cancelled, successor) = (mode(2), mode(3), mode(4));
    let active = setting_authorized(&mut state, first, 20);
    for (setting, number) in [(cancelled, 30), (successor, 40)] {
        let effects = command(&mut state, setting_command(setting, number));
        assert_eq!(
            effects,
            vec![OwnerEffect::SettingQueued {
                input: input(run.generation, number).input,
                setting,
            }]
        );
    }
    let removed = command(
        &mut state,
        SessionOwnerCommand::CancelSetting {
            input: input(run.generation, 30).input,
            setting: cancelled,
        },
    );
    assert_eq!(
        removed,
        vec![OwnerEffect::Reply(SessionOwnerReply::SettingFinished {
            setting: cancelled,
            remote: RemoteEffect::None,
            saved: false,
        })]
    );
    let confirmed = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: active,
            observation: SettingObservation::Applied(SettingValueId("off".into())),
        }),
    );
    assert!(confirmed.iter().any(|effect| matches!(effect,
        OwnerEffect::Store(SessionStoreRequest::RecordConfirmedSetting { setting, .. }) if *setting == first
    )));
    assert!(
        !confirmed
            .iter()
            .any(|effect| matches!(effect, OwnerEffect::Authorize { .. }))
    );

    let saved = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting: first,
            outcome: EffectOutcome::Applied,
        }),
    );
    let terminal = saved.iter().position(|effect| matches!(effect,
        OwnerEffect::Reply(SessionOwnerReply::SettingFinished { setting, saved: true, .. }) if *setting == first
    )).expect("the first write settles");
    let next = saved.iter().position(|effect| matches!(effect,
        OwnerEffect::Authorize { work: AuthorizedWork::Setting { setting, .. }, .. } if *setting == successor
    )).expect("the next live setting gets its turn");
    assert!(terminal < next);
}

#[test]
fn setting_deadline_releases_a_waiter_without_passing_an_unanswered_same_kind_fence() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let first = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(2)),
        },
        kind: ProviderSettingKind::Mode,
    };
    let second = OwnerSetting {
        change: RunAttempt {
            attempt: SettingApplication(uuid(3)),
            ..first.change
        },
        ..first
    };
    setting_authorized(&mut state, first, 20);
    let queued = command(&mut state, setting_command(second, 30));
    assert_eq!(
        queued,
        vec![OwnerEffect::SettingQueued {
            input: input(run.generation, 30).input,
            setting: second,
        }]
    );

    let expired = deadline(&mut state, OwnerDeadline::SettingWire(first));
    assert!(
        expired.contains(&OwnerEffect::Reply(SessionOwnerReply::SettingFinished {
            setting: first,
            remote: RemoteEffect::Unknown,
            saved: false,
        }))
    );
    assert!(
        expired.contains(&OwnerEffect::Reply(SessionOwnerReply::SettingFinished {
            setting: second,
            remote: RemoteEffect::None,
            saved: false,
        }))
    );
    assert!(!expired.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Authorize { .. } | OwnerEffect::Store(_)
    )));
}

#[test]
fn late_setting_readback_keeps_the_previously_published_catalogue() {
    use crate::{ProviderModeObservation, ProviderSettingsCatalogRecord};

    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let mode = |number| OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(number)),
        },
        kind: ProviderSettingKind::Mode,
    };
    let previous_record = Arc::new(ProviderSettingsCatalogRecord {
        current_mode: Some("agent".into()),
        ..Default::default()
    });
    let first = mode(2);
    let authorization = setting_authorized(&mut state, first, 20);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
                value: SettingValueId("agent".into()),
                catalogue: Arc::clone(&previous_record),
                fast: None,
                mode_reason: None,
            })),
        }),
    );
    let previously_published = state
        .ports
        .settings_catalogue
        .clone()
        .expect("first catalogue");
    let previous_projection = state.snapshot();
    apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting: first,
            outcome: EffectOutcome::Applied,
        }),
    );

    let late = mode(3);
    let authorization = setting_authorized(&mut state, late, 30);
    deadline(&mut state, OwnerDeadline::SettingWire(late));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::Refused {
                current: Some(SettingValueId("ask".into())),
                catalogue: Some(Arc::new(ProviderSettingsCatalogRecord {
                    current_mode: Some("ask".into()),
                    mode_observation: ProviderModeObservation::FromCatalogue,
                    ..Default::default()
                })),
            },
        }),
    );

    let updated = state
        .ports
        .settings_catalogue
        .as_ref()
        .expect("updated catalogue");
    assert_eq!(updated.current_mode.as_deref(), Some("ask"));
    assert_eq!(&**previously_published, previous_record.as_ref());
    assert_eq!(previously_published.current_mode.as_deref(), Some("agent"));
    assert_eq!(
        previous_projection
            .projection
            .settings
            .expect("previous settings")
            .mode
            .as_deref(),
        Some("agent")
    );
}

#[path = "lifecycle/owner_retirement_test.rs"]
mod owner_retirement_test;

#[test]
fn newer_receipts_never_erase_an_earlier_reader_gap() {
    for newer_first in [false, true] {
        let mut state = fresh();
        let run = restore_live(&mut state, 1);
        let publish = |state: &mut SessionOwnerState| {
            let effects = apply(
                state,
                OwnerEvent::Stream {
                    run: run.generation,
                    expected_turn: None,
                    event: session_event_model::SessionEvent::CapabilitiesChanged {
                        capabilities: session_event_model::CapabilityReport::default(),
                    },
                },
            );
            let [OwnerEffect::Publish(PublicationBatch::Commit { id, .. })] = effects.as_slice()
            else {
                panic!("expected just the live update, without an expiry: {effects:?}");
            };
            *id
        };
        let first = publish(&mut state);
        let second = publish(&mut state);
        let applied = OwnerEvent::Publication(PublicationResult::Applied(second));
        if newer_first {
            apply(&mut state, applied.clone());
        }
        let refused = apply(
            &mut state,
            OwnerEvent::Publication(PublicationResult::Refused(first)),
        );
        let retry = OwnerDeadline::Rebase(first);
        assert_eq!(
            refused,
            [OwnerEffect::Arm {
                deadline: retry.clone(),
                budget: std::time::Duration::from_secs(10),
            }]
        );
        if !newer_first {
            apply(&mut state, applied);
        }
        assert!(
            state.has_pending_deadline(&retry),
            "a newer successful offer cannot repair the gap"
        );
        let third = publish(&mut state);
        assert!(
            apply(
                &mut state,
                OwnerEvent::Publication(PublicationResult::Refused(third))
            )
            .is_empty(),
            "a second refusal must not restart or duplicate the timer"
        );
        let effects = deadline(&mut state, retry.clone());
        assert!(!state.has_pending_deadline(&retry));
        assert_late(&state, OwnerEvent::Deadline(retry));
        let [OwnerEffect::Publish(PublicationBatch::Rebase { id, .. })] = effects.as_slice() else {
            panic!("expected just the next reader baseline, without an expiry: {effects:?}");
        };
        let rebase = *id;
        assert_late(
            &state,
            OwnerEvent::Publication(PublicationResult::Refused(second)),
        );
        for stale in [
            BatchId {
                incarnation: OwnerIncarnation(uuid(777)),
                ..rebase
            },
            BatchId {
                sequence: rebase.sequence + 1,
                ..rebase
            },
        ] {
            assert_late(
                &state,
                OwnerEvent::Publication(PublicationResult::Refused(stale)),
            );
        }
        let again = apply(
            &mut state,
            OwnerEvent::Publication(PublicationResult::Refused(rebase)),
        );
        assert_eq!(
            again,
            [OwnerEffect::Arm {
                deadline: OwnerDeadline::Rebase(rebase),
                budget: std::time::Duration::from_secs(10),
            }]
        );
    }
}

#[test]
fn a_direct_prompt_names_the_input_waiting_for_its_dispatch_mark() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let first = input(run.generation, 2);
    let effects = enqueue_prompt(&mut state, &first);
    assert!(
        effects.contains(&OwnerEffect::Store(SessionStoreRequest::MarkDispatch(
            TurnDispatchMark {
                input: first,
                budget: std::time::Duration::from_secs(10)
            }
        )))
    );
    assert_eq!(state.snapshot().turn, SessionTurn::Idle);

    let result = decide(
        &state,
        OwnerEvent::Command(SessionOwnerCommand::Prompt {
            input: input(run.generation, 3),
            admission: PromptAdmission::Direct,
        }),
    );
    let Err(SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(effect))) = result
    else {
        panic!("the prompt must refuse with the effect that holds admission");
    };
    assert_eq!(effect, EffectInProgress::PromptDispatch);
    assert_eq!(
        crate::session_refusal_answers::effect_in_progress_answer(effect, &state.snapshot()),
        "the Router is preparing a prompt. Wait for it before sending again",
    );
}

#[test]
fn setting_cannot_overtake_an_input_waiting_for_its_dispatch_mark() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    let effects = enqueue_prompt(&mut state, &prompt);
    assert!(
        effects.contains(&OwnerEffect::Store(SessionStoreRequest::MarkDispatch(
            TurnDispatchMark {
                input: prompt.clone(),
                budget: std::time::Duration::from_secs(10)
            }
        )))
    );
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(3)),
        },
        kind: ProviderSettingKind::Fast,
    };

    assert!(matches!(
        decide(&state, OwnerEvent::Command(setting_command(setting, 3))),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::SettingEffectInProgress(SettingEffectInProgress::PromptInProgress)
        ))
    ));
    let key = authorization(&apply(&mut state, mark_prompt(&prompt)));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    end_turn(&mut state, key);
    setting_authorized(&mut state, setting, 3);
}

#[test]
fn conversation_reset_only_changes_reload_target_for_the_live_generation() {
    let mut state = fresh();
    let ended = restore_live(&mut state, 1);
    apply(&mut state, OwnerEvent::RunLost(ended.generation));
    let live = restore_live(&mut state, 2);
    let before = state.snapshot();
    let reset = |run| OwnerEvent::ConversationReset {
        run,
        new_provider_session_id: switchboard_harness_contracts::HarnessSessionId(
            "inner".to_owned(),
        ),
    };
    assert_late(&state, reset(ended.generation));
    let effects = apply(&mut state, reset(live.generation));
    assert_eq!(
        effects,
        vec![OwnerEffect::RecordProviderSessionReset {
            run: live.generation,
            new_provider_session_id: switchboard_harness_contracts::HarnessSessionId(
                "inner".to_owned()
            )
        }]
    );
    assert_eq!(state.snapshot(), before);
}
