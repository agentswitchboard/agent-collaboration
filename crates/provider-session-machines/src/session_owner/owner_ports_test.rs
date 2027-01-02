use super::*;

fn close_outcome(effects: &[OwnerEffect], run: RunAttempt<CloseAttempt>, outcome: CloseOutcome) {
    let reply = SessionOwnerReply::CloseFinished { run, outcome };
    assert!(effects.contains(&OwnerEffect::Reply(reply)));
}

#[test]
fn t7_confirmed_close_is_applied_and_releases_the_run() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply(&mut state, close_reply(closing, WireOutcome::Confirmed(())));
    close_outcome(&effects, closing, CloseOutcome::Confirmed);
    let expected = SessionLifecycle::NotLoaded {
        last: run.generation,
    };
    assert_eq!(state.snapshot().lifecycle, expected);
}

#[test]
fn t7_router_only_close_sends_no_remote_close() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = RunAttempt {
        generation: run.generation,
        attempt: CloseAttempt(uuid(2)),
    };
    let effects = command(
        &mut state,
        SessionOwnerCommand::CloseWithCapability(CloseRequest {
            run: closing,
            provider_supports_close: false,
        }),
    );
    close_outcome(&effects, closing, CloseOutcome::RouterOnly);
    assert!(!effects.contains(&OwnerEffect::Wire(SessionWireRequest::Close(closing))));
    assert_eq!(
        state.snapshot().projection.state,
        session_event_model::SessionState::Unloaded
    );
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
}

#[test]
fn t7_drain_expiry_reports_close_known_unsent_even_when_cancel_was_sent() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    send_prompt(&mut state, &prompt);
    let closing = RunAttempt {
        generation: run.generation,
        attempt: CloseAttempt(uuid(3)),
    };
    let effects = command(
        &mut state,
        SessionOwnerCommand::Close {
            generation: closing.generation,
            attempt: closing.attempt,
        },
    );
    let cancel = authorization(&effects);
    assert_eq!(
        cancel.target,
        AuthorizationTarget::ExistingTurn { turn: prompt.turn }
    );
    assert!(effects.contains(&OwnerEffect::DrainCancel(cancel.clone())));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::CancelDrainFinished(cancel.clone())),
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::CancelTaken {
            authorization: cancel,
            drain: CancelDrainReport::Drained,
        }),
    );
    assert!(!effects.contains(&OwnerEffect::Wire(SessionWireRequest::Close(closing))));
    let effects = deadline(&mut state, OwnerDeadline::Close(closing));
    close_outcome(&effects, closing, CloseOutcome::DrainExpired);
    assert!(!effects.contains(&OwnerEffect::Wire(SessionWireRequest::Close(closing))));
}

#[test]
fn t7_definite_close_refusal_on_live_leaves_the_run_usable() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply(&mut state, close_reply(closing, WireOutcome::Refused));
    close_outcome(&effects, closing, CloseOutcome::RefusedLive);
    assert_eq!(
        CloseOutcome::RefusedLive.human_phrase(),
        "the close was refused; the session is still open"
    );
    assert_late(&state, OwnerEvent::Deadline(OwnerDeadline::Close(closing)));
    send_prompt(&mut state, &input(run.generation, 3));
}

#[test]
fn t7_definite_close_refusal_during_loading_leaves_not_loaded() {
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply(&mut state, close_reply(closing, WireOutcome::Refused));
    close_outcome(&effects, closing, CloseOutcome::RefusedLoading);
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
}

#[test]
fn t7_indeterminate_sent_close_releases_local_run_and_keeps_unknown_effect() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply(&mut state, close_reply(closing, WireOutcome::Unknown));
    close_outcome(&effects, closing, CloseOutcome::OutcomeUnknown);
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
    assert!(restore_live(&mut state, 3).generation > run.generation);
}

#[test]
fn t2_revoke_and_take_report_distinct_dispositions() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    enqueue_prompt(&mut state, &prompt);
    let key = authorization(&apply(&mut state, mark_prompt(&prompt)));
    assert_eq!(state.snapshot().turn, SessionTurn::Idle);
    let expiring = deadline(&mut state, OwnerDeadline::Enqueue(key.clone()));
    assert!(expiring.contains(&OwnerEffect::Revoke {
        authorization: key.clone(),
        reason: RevokeReason::EnqueueExpired
    }));
    let mut taken = state.clone();
    let revoked = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Revoked(key.clone())),
    );
    assert!(
        revoked.contains(&OwnerEffect::Store(SessionStoreRequest::UndoDispatch(
            prompt.clone()
        )))
    );
    assert_late(
        &state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    let effects = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::UndoDispatch {
            input: prompt.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
            input: prompt.clone(),
            reason: RevokeReason::EnqueueExpired
        }))
    );

    apply(
        &mut taken,
        OwnerEvent::Dispatch(DispatchResult::AlreadyTaken(key.clone())),
    );
    assert_eq!(
        taken.snapshot().turn,
        SessionTurn::Running { turn: prompt.turn }
    );
    assert_late(
        &taken,
        OwnerEvent::Deadline(OwnerDeadline::Enqueue(key.clone())),
    );
    let finished = end_turn(&mut taken, key);
    assert!(
        finished.contains(&OwnerEffect::Reply(SessionOwnerReply::PromptCompleted {
            input: prompt,
            completion: PromptCompletion {
                turn_usage: None,
                stop_reason: session_event_model::StopReason::EndTurn,
                local_cause: None,
                response: String::new(),
            },
        }))
    );
}

#[test]
fn t7_unloaded_run_on_lost_connection_can_restore_only_after_new_epoch() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let old = state.snapshot().owner;
    apply(&mut state, OwnerEvent::ConnectionLost);
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::Restore {
                attempt: LoadAttempt(uuid(2)),
                via: RestoreVia::Load
            })
        ),
        Err(SessionOwnerRejection::Refused(_))
    ));
    let owner = OwnerAddress {
        connection_epoch: ConnectionEpoch(uuid(3)),
        ..old
    };
    state = state
        .decide(OwnerMailboxEvent {
            owner,
            event: OwnerEvent::ConnectionAttached,
        })
        .expect("new epoch attached")
        .next;
    assert!(restore_live(&mut state, 4).generation > run.generation);
    assert!(matches!(
        state.decide(OwnerMailboxEvent {
            owner: old,
            event: OwnerEvent::ConnectionLost
        }),
        Err(SessionOwnerRejection::IgnoredLate)
    ));
}

#[path = "owner_registration_deadline_test.rs"]
mod registration_deadline_tests;

#[test]
fn t1_create_is_not_live_until_the_adopted_opening_activates() {
    let mut state = fresh();
    let operation = uuid(1);
    command(&mut state, SessionOwnerCommand::Create { operation });
    assert_late(
        &state,
        OwnerEvent::Create(CreateProgress::Activated {
            operation,
            facts: Box::default(),
        }),
    );
    let adoption = apply(
        &mut state,
        OwnerEvent::Create(CreateProgress::ProviderId {
            operation,
            provider_id: "provider-id".into(),
        }),
    );
    assert!(adoption.contains(&OwnerEffect::AdoptProviderId {
        operation,
        provider_id: "provider-id".into()
    }));
    assert!(matches!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let mut duplicate = state.clone();
    assert!(
        apply(
            &mut duplicate,
            OwnerEvent::Create(CreateProgress::AlreadyOwned { operation })
        )
        .contains(&OwnerEffect::CreateSettled {
            operation,
            outcome: CreateOutcome::SessionIdInUse
        })
    );
    assert_late(
        &state,
        OwnerEvent::Create(CreateProgress::Activated {
            operation,
            facts: Box::default(),
        }),
    );
    let preparing = apply(
        &mut state,
        OwnerEvent::Create(CreateProgress::Configured {
            operation,
            facts: Box::default(),
        }),
    );
    let generation = SessionGeneration::from_number(1);
    assert_eq!(
        preparing,
        vec![OwnerEffect::ActivateCreated {
            operation,
            generation,
            facts: Box::default()
        }]
    );
    assert!(matches!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let mut refused = state.clone();
    let refused_effects = apply(
        &mut refused,
        OwnerEvent::Create(CreateProgress::Failed {
            operation,
            remote: RemoteEffect::Applied,
        }),
    );
    assert_eq!(
        refused_effects,
        vec![OwnerEffect::CreateSettled {
            operation,
            outcome: CreateOutcome::Failed(RemoteEffect::Applied),
        }]
    );
    assert!(matches!(
        refused.snapshot().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let admitted = apply(
        &mut state,
        OwnerEvent::Create(CreateProgress::Activated {
            operation,
            facts: Box::default(),
        }),
    );
    assert!(admitted.contains(&OwnerEffect::CreateSettled {
        operation,
        outcome: CreateOutcome::Adopted(generation)
    }));
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::Live { generation }
    );
    assert_late(
        &state,
        OwnerEvent::Create(CreateProgress::Activated {
            operation,
            facts: Box::default(),
        }),
    );
}

#[test]
fn t4_dependent_input_receives_exact_restore_result_before_its_unsent_terminal_offer() {
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    let prompt = input(run.generation, 2);
    enqueue_prompt(&mut state, &prompt);
    let effects = deadline(&mut state, OwnerDeadline::RestoreWire(run));
    let report = effects.iter().position(|effect| matches!(effect, OwnerEffect::RestoreSettled { operation, result }
        if *operation == prompt.operation && result.attempt == run && result.phase == RestorePhase::Attempted))
        .expect("attempt result for the dependent operation");
    let unsent = effects
        .iter()
        .position(|effect| {
            matches!(effect, OwnerEffect::Store(SessionStoreRequest::RecordTerminal { reply, .. })
            if **reply == SessionOwnerReply::InputUnsent {
                input: prompt.clone(),
                reason: RevokeReason::RestoreDidNotActivate,
            })
        })
        .expect("input is known unsent");
    assert!(report < unsent);
}

#[test]
fn t5_terminal_store_expiry_returns_observation_without_a_reread() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply_pending(&mut state, close_reply(closing, WireOutcome::Confirmed(())));
    let write = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, .. }) => Some(*write),
            _ => None,
        })
        .expect("terminal offered to the lane");
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, OwnerEffect::Reply(_)))
    );
    let expired = deadline(&mut state, OwnerDeadline::TerminalStore(write));
    assert_eq!(
        expired,
        vec![OwnerEffect::ReplyUnsaved(
            SessionOwnerReply::CloseFinished {
                run: closing,
                outcome: CloseOutcome::Confirmed
            }
        )]
    );
    assert_late(
        &state,
        OwnerEvent::Store(SessionStoreResult::Terminal {
            write,
            outcome: EffectOutcome::Applied,
        }),
    );
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::NotLoaded {
            last: run.generation
        }
    );
}

#[test]
fn t5_terminal_store_settlement_survives_connection_reattachment() {
    let mut state = fresh();
    let live = restore_live(&mut state, 1);
    let closing = start_close(&mut state, live.generation, 2);
    let effects = apply_pending(&mut state, close_reply(closing, WireOutcome::Confirmed(())));
    let write = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, reply })
                if matches!(reply.as_ref(), SessionOwnerReply::CloseFinished { .. }) =>
            {
                Some(*write)
            }
            _ => None,
        })
        .expect("close terminal write");
    let old_address = state.snapshot().owner;
    apply(&mut state, OwnerEvent::ConnectionLost);
    let new_address = OwnerAddress {
        connection_epoch: ConnectionEpoch(uuid(3)),
        ..old_address
    };
    state = state
        .decide(OwnerMailboxEvent {
            owner: new_address,
            event: OwnerEvent::ConnectionAttached,
        })
        .expect("replacement connection")
        .next;
    let deadline = OwnerDeadline::TerminalStore(write);
    assert!(state.has_pending_deadline(&deadline));
    let settled = state
        .decide(OwnerMailboxEvent {
            owner: old_address,
            event: OwnerEvent::Store(SessionStoreResult::Terminal {
                write,
                outcome: EffectOutcome::Applied,
            }),
        })
        .expect("same-incarnation terminal write can settle after reattachment");
    assert_eq!(settled.effects.owner, new_address);
    assert_eq!(
        settled.effects.effects,
        vec![OwnerEffect::Reply(SessionOwnerReply::CloseFinished {
            run: closing,
            outcome: CloseOutcome::Confirmed,
        })]
    );
    assert!(!settled.next.has_pending_deadline(&deadline));
}

#[test]
fn t6_refused_terminal_batch_rebases_without_a_later_business_event() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let closing = start_close(&mut state, run.generation, 2);
    let effects = apply(&mut state, close_reply(closing, WireOutcome::Confirmed(())));
    let closed_batch = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { id, facts })
                if facts.contains(&PublicationFact::Live(SessionPublication::Closed(
                    run.generation,
                ))) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("committed Closed batch");
    let refused = apply(
        &mut state,
        OwnerEvent::Publication(PublicationResult::Refused(closed_batch)),
    );
    assert!(refused.iter().any(|effect| matches!(effect, OwnerEffect::Arm { deadline: OwnerDeadline::Rebase(id), .. } if *id == closed_batch)));
    let rebasing = deadline(&mut state, OwnerDeadline::Rebase(closed_batch));
    let rebase = rebasing
        .into_iter()
        .find_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Rebase {
                id,
                baseline,
                history,
            }) => {
                assert_eq!(history, HistoryAvailability::Unavailable);
                assert_eq!(
                    baseline.lifecycle,
                    SessionLifecycle::NotLoaded {
                        last: run.generation
                    }
                );
                Some(id)
            }
            _ => None,
        })
        .expect("rebase offer");
    assert_late(
        &state,
        OwnerEvent::Publication(PublicationResult::Applied(closed_batch)),
    );
    apply(
        &mut state,
        OwnerEvent::Publication(PublicationResult::Applied(rebase)),
    );
    assert!(!state.has_pending_deadline(&OwnerDeadline::Rebase(rebase)));
}

#[test]
fn t5_late_restore_mode_correlation_releases_only_its_own_fence() {
    let mut state = fresh();
    let first = open_wire(&mut state, 1);
    let application = SettingApplication(uuid(2));
    let effects = apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run: first,
            replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                model: None,
                effort: None,
                fast_fallback_application: None,
                catalogue: auto_catalogue(),
                router_auto_requested: false,
                mode: RestoredMode::Reapply {
                    application,
                    value: SettingValueId("auto".into()),
                },
                fast_on: None,
            }),
        }),
    );
    let setting = effects
        .iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreMode { setting, .. }) => Some(*setting),
            _ => None,
        })
        .expect("mode write correlation");
    deadline(&mut state, OwnerDeadline::RestoreMode(first));
    finish_preparation(&mut state, first);
    let close = start_close(&mut state, first.generation, 3);
    apply(&mut state, close_reply(close, WireOutcome::Confirmed(())));
    let next = restore_live(&mut state, 4);

    let current = state.snapshot();
    let current_catalogue = state.ports.settings_catalogue.clone();
    let late_catalogue = Arc::new(ProviderSettingsCatalog::from_record(
        crate::ProviderSettingsCatalogRecord {
            current_mode: Some("auto".into()),
            ..Default::default()
        },
    ));
    let wrong_run = RunAttempt {
        generation: next.generation,
        ..first
    };
    assert_late(
        &state,
        OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run: wrong_run,
            setting,
            outcome: RestoreModeOutcome::Confirmed(SettingValueId("auto".into())),
            catalogue: Some(late_catalogue.clone()),
        }),
    );
    assert_eq!(
        state
            .ports
            .restore_setting_fences
            .get(&ProviderSettingKind::Mode),
        Some(&(first, setting))
    );
    let released = apply(
        &mut state,
        OwnerEvent::Wire(SessionWireResult::RestoreMode {
            run: first,
            setting,
            outcome: RestoreModeOutcome::Confirmed(SettingValueId("auto".into())),
            catalogue: Some(late_catalogue),
        }),
    );
    assert!(released.is_empty());
    assert_eq!(state.snapshot(), current);
    assert_eq!(state.ports.settings_catalogue, current_catalogue);
    assert!(
        !state
            .ports
            .restore_setting_fences
            .contains_key(&ProviderSettingKind::Mode)
    );
}

#[test]
fn t5_late_restore_fast_confirmation_updates_value_and_keeps_the_existing_hold() {
    let mut state = fresh();
    let (run, setting) = time_out_restore_fast_off(&mut state);

    let published = apply(&mut state, late_fast_off(run, setting));
    assert!(state.snapshot().settings_block_input);
    assert_eq!(
        state.snapshot().settings.get(&ProviderSettingKind::Fast),
        Some(&SettingEvidence {
            value: ObservedSetting::LastConfirmed(SettingValueId("off".into())),
            cause: None,
        })
    );
    assert!(published.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Publish(PublicationBatch::Commit { facts, .. })
            if facts.iter().any(|fact| matches!(fact,
                PublicationFact::Settings { run: generation, accepted: Some(settings), .. }
                    if *generation == run.generation && settings.catalogue.fast_observed() == crate::FastObserved::Off))
    )));
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::AcceptSettings {
                generation: run.generation,
            }),
        ),
        Err(SessionOwnerRejection::Refused(_))
    ));
    let retry = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(3)),
        },
        kind: ProviderSettingKind::Fast,
    };
    let authorization = setting_authorized(&mut state, retry, 30);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation: SettingObservation::Applied(SettingValueId("off".into())),
        }),
    );
    assert!(!state.snapshot().settings_block_input);
}

#[test]
fn t5_late_restore_fast_confirmation_cannot_change_a_replacement_run() {
    let mut state = fresh();
    let (first, setting) = time_out_restore_fast_off(&mut state);
    let close = start_close(&mut state, first.generation, 3);
    apply(&mut state, close_reply(close, WireOutcome::Confirmed(())));
    restore_live(&mut state, 4);

    let current = state.snapshot();
    let current_catalogue = state.ports.settings_catalogue.clone();
    let released = apply(&mut state, late_fast_off(first, setting));
    assert!(released.is_empty());
    assert_eq!(state.snapshot(), current);
    assert_eq!(state.ports.settings_catalogue, current_catalogue);
    assert!(
        !state
            .ports
            .restore_setting_fences
            .contains_key(&ProviderSettingKind::Fast)
    );
}

fn time_out_restore_fast_off(
    state: &mut SessionOwnerState,
) -> (RunAttempt<LoadAttempt>, OwnerSetting) {
    state.cell.keep_fast_off = true;
    let run = open_wire(state, 1);
    let effects = apply(
        state,
        OwnerEvent::Wire(SessionWireResult::Restore {
            run,
            replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
            outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                model: None,
                effort: None,
                fast_fallback_application: None,
                catalogue: fast_catalogue(true),
                router_auto_requested: false,
                mode: RestoredMode::Observed,
                fast_on: Some(SettingApplication(uuid(2))),
            }),
        }),
    );
    let setting = effects
        .into_iter()
        .find_map(|effect| match effect {
            OwnerEffect::Wire(SessionWireRequest::RestoreFastOff { setting, .. }) => Some(setting),
            _ => None,
        })
        .expect("restore Fast write");
    deadline(state, OwnerDeadline::RestoreFastOff(run));
    finish_preparation(state, run);
    assert!(state.snapshot().settings_block_input);
    (run, setting)
}

fn late_fast_off(run: RunAttempt<LoadAttempt>, setting: OwnerSetting) -> OwnerEvent {
    OwnerEvent::Prepare(RestorePreparation::FastOff {
        run,
        setting,
        observation: SettingEvidence {
            value: ObservedSetting::Confirmed(SettingValueId("off".into())),
            cause: None,
        },
        catalogue: Some(fast_catalogue(false)),
    })
}

fn fast_catalogue(fast: bool) -> Arc<ProviderSettingsCatalog> {
    Arc::new(ProviderSettingsCatalog::from_record(
        crate::ProviderSettingsCatalogRecord {
            config_options: vec![crate::ProviderConfigOption {
                id: "fast".into(),
                name: "Fast".into(),
                category: Some(ProviderSettingKind::Fast),
                current_value: crate::ProviderConfigValue::Boolean(fast),
                choices: Vec::new(),
            }],
            ..Default::default()
        },
    ))
}

#[test]
fn t2_definite_prompt_required_can_replace_the_steer_once_after_durable_unmark() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let foreground = input(run.generation, 2);
    let foreground_key = send_prompt(&mut state, &foreground);
    let steering = OwnerInput {
        turn: foreground.turn,
        ..input(run.generation, 3)
    };
    command(
        &mut state,
        SessionOwnerCommand::Prompt {
            input: steering.clone(),
            admission: PromptAdmission::Auto {
                steering_supported: true,
            },
        },
    );
    let marked = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::SteerDispatch {
            input: steering.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    let old = authorization(&marked);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(old.clone())),
    );
    end_turn(&mut state, foreground_key);

    let replacement_turn = TurnId(uuid(4));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::PromptRequired {
            authorization: old.clone(),
            replacement_turn,
        }),
    );
    let unmarked = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::UndoDispatch {
            input: steering.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    let replacement_input = OwnerInput {
        turn: replacement_turn,
        ..steering
    };
    assert!(unmarked.contains(&OwnerEffect::Store(
        SessionStoreRequest::MarkQueuedDispatch(replacement_input.clone())
    )));
    let offered = apply(&mut state, mark_prompt(&replacement_input));
    let replacement_key = authorization(&offered);
    assert_eq!(replacement_key.input_id, old.input_id);
    assert_eq!(replacement_key.run, old.run);
    assert!(replacement_key.authorization_seq > old.authorization_seq);
    assert_late(
        &state,
        OwnerEvent::Dispatch(DispatchResult::PromptRequired {
            authorization: old,
            replacement_turn,
        }),
    );
}

#[test]
fn t2_named_steer_does_not_prompt_after_the_harness_requires_a_prompt() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let foreground = input(run.generation, 2);
    let foreground_key = send_prompt(&mut state, &foreground);
    let steering = OwnerInput {
        turn: foreground.turn,
        ..input(run.generation, 3)
    };
    command(
        &mut state,
        SessionOwnerCommand::Steer {
            input: steering.clone(),
            supported: true,
            origin: SteerOrigin::Named,
        },
    );
    let marked = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::SteerDispatch {
            input: steering.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    let old = authorization(&marked);
    assert!(marked.contains(&OwnerEffect::Authorize {
        authorization: old.clone(),
        work: AuthorizedWork::Steer {
            input: steering.clone(),
            origin: SteerOrigin::Named
        },
    }));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(old.clone())),
    );
    end_turn(&mut state, foreground_key);

    let settled = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SteerNeedsPrompt(old)),
    );

    assert!(
        settled.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
            input: steering,
            reason: RevokeReason::NoActiveTurn,
        }))
    );
    assert!(!settled.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Authorize { .. }
            | OwnerEffect::Store(
                SessionStoreRequest::MarkDispatch(_) | SessionStoreRequest::MarkQueuedDispatch(_)
            )
    )));
}

#[test]
fn t4_restore_batches_replay_settings_and_idle_only_after_activation() {
    use session_event_model::{SessionItem, SessionItemKind};
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    let item = SessionItem {
        item_id: "replayed-item".into(),
        kind: SessionItemKind::UserMessage,
        text: Some("restored passage".into()),
    };
    assert!(
        apply(
            &mut state,
            OwnerEvent::RoutedTool(RoutedTool::Replay {
                run,
                item: item.clone()
            })
        )
        .is_empty()
    );
    let preparing = apply(&mut state, restore_reply(run));
    assert!(publication_for(run.generation, &preparing).is_none());
    assert!(apply(&mut state, host_ready(run)).is_empty());
    assert!(matches!(
        state.snapshot().lifecycle,
        SessionLifecycle::Loading { .. }
    ));

    assert_late(&state, activated(run, Ok(())));
    let activation = apply(
        &mut state,
        OwnerEvent::Prepare(RestorePreparation::RouteReady(run)),
    );
    assert!(
        matches!(activation.as_slice(), [OwnerEffect::ActivateRestored { run: exact, .. }] if *exact == run)
    );
    assert!(matches!(
        state.snapshot().lifecycle,
        SessionLifecycle::Loading { .. }
    ));
    let mut refused = state.clone();
    let refusal = activated(run, Err(ActivationRefusal::OpeningNotHeld));
    let refused_effects = apply(&mut refused, refusal);
    assert!(publication_for(run.generation, &refused_effects).is_none());
    let retirement = OwnerEffect::RetireRoute(run.generation, RouteRetirement::RestoreFailed);
    assert!(refused_effects.contains(&retirement));
    assert!(matches!(refused.snapshot().last_restore, Some(result)
    if result.attempt == run && result.disposition == RestoreDisposition::Retired {
        failure: RestoreFailure::LocalPrerequisite { stage: PreparationStage::Route },
        remote: RemoteEffect::Applied,
    }));
    assert_late(&refused, activated(run, Ok(())));
    let committed = apply(&mut state, activated(run, Ok(())));
    let batches: Vec<_> = committed
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) => Some(facts.as_slice()),
            _ => None,
        })
        .collect();
    assert!(matches!(batches.as_slice(), [[
        PublicationFact::ReplayBoundary(boundary),
        PublicationFact::Replay { run: replay_run, event: session_event_model::SessionEvent::ItemStarted { item: replayed } },
        PublicationFact::Capabilities { run: capability_run, .. },
        PublicationFact::Settings { run: settings_run, .. },
        PublicationFact::Live(SessionPublication::Activated { run: idle_run, .. }),
    ]] if *boundary == run && *replay_run == run && *replayed == item
        && *capability_run == run.generation && *settings_run == run.generation && *idle_run == run));
    assert_eq!(
        state.snapshot().lifecycle,
        SessionLifecycle::Live {
            generation: run.generation
        }
    );
    assert_late(
        &state,
        OwnerEvent::RoutedTool(RoutedTool::Replay { run, item }),
    );
}

#[test]
fn refused_running_fast_change_preserves_keep_fast_off_hold_until_confirmed() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    state.cell.keep_fast_off = true;
    state.ports.settings_catalogue = Some(fast_catalogue(false));
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(11)),
        },
        kind: ProviderSettingKind::Fast,
    };
    let effects = command(
        &mut state,
        SessionOwnerCommand::Set {
            input: InputId::generate(),
            setting,
            value: SettingValueId("on".to_owned()),
            expected_model: None,
        },
    );
    assert!(
        state.cell.keep_fast_off,
        "starting a fast change must not clear keep_fast_off before confirmation"
    );
    let auth = authorization(&effects);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(auth.clone())),
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: auth,
            observation: SettingObservation::Refused {
                current: Some(SettingValueId("off".to_owned())),
                catalogue: Some((*fast_catalogue(false)).clone().into_record()),
            },
        }),
    );
    assert!(
        state.cell.keep_fast_off,
        "a refused fast change must keep keep_fast_off intact"
    );
}
