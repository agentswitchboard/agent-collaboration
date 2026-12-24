use super::*;

#[tokio::test]
async fn scripted_single_response_credits_primary_prompt_and_steer_without_crediting_unmentioned_input()
 {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::CoalescePromptAndSteer,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let (primary, primary_authorization, primary_terminal) = held_prompt(&mut setup, &owner).await;
    let steer = setup.input(&owner, primary.turn).await;
    let mut steer_caller = start_delivery(
        &owner,
        steer.clone(),
        SessionOwnerCommand::Steer {
            input: steer.clone(),
            supported: true,
            origin: SteerOrigin::Named,
        },
    )
    .await;
    let Some(ScriptObservation::SteerTaken(steer_authorization, turn)) =
        setup.observations.recv().await
    else {
        panic!("scripted harness must take the exact steer");
    };
    assert_eq!(turn, primary.turn);
    assert_eq!(steer_authorization.input_id, steer.input);
    assert_eq!(
        steer_authorization.incarnation,
        primary_authorization.incarnation
    );
    assert_eq!(steer_authorization.run, primary.generation);
    assert_pending(&mut steer_caller.accepted);
    assert_pending(&mut steer_caller.terminal);

    let queued = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let mut queued_caller = start_delivery(
        &owner,
        queued.clone(),
        SessionOwnerCommand::Prompt {
            input: queued.clone(),
            admission: PromptAdmission::Queue,
        },
    )
    .await;
    assert_eq!(
        queued_caller.accepted.await.unwrap(),
        InputAcceptance::Queued
    );
    assert!(observations(&mut setup).is_empty());

    setup
        .script
        .finish_prompt_and_steer(&primary_authorization, &steer_authorization);
    assert_prompt_end(&primary, primary_terminal.await.expect("primary settles"));
    let queued_authorization = exact_prompt_take(
        &mut setup.observations,
        primary_authorization.incarnation,
        &queued,
    )
    .await;
    assert_ne!(queued_authorization, primary_authorization);
    assert_ne!(queued_authorization, steer_authorization);
    owner
        .snapshots()
        .wait_for(|snapshot| {
            snapshot.publication == PublicationStatus::Current
                && snapshot.turn == SessionTurn::Running { turn: queued.turn }
        })
        .await
        .expect("queued turn is published");
    let events = setup
        .script
        .run_events(primary_authorization.incarnation)
        .unwrap();
    let replay = replay_after_stream_marker(&setup.hub, &board, &events, primary.generation).await;
    assert!(observations(&mut setup).is_empty());
    let steer_result = steer_caller
        .terminal
        .try_recv()
        .expect("credited steer must settle before queued prompt takes");
    assert!(steer_result.saved);
    assert_eq!(
        steer_result.reply,
        SessionOwnerReply::InputFinished {
            input: steer.clone(),
            remote: RemoteEffect::Applied,
        }
    );
    assert_eq!(
        steer_caller
            .accepted
            .try_recv()
            .expect("credited steer acceptance"),
        InputAcceptance::Steered {
            joined_operation: Some(primary.operation),
        }
    );
    assert_pending(&mut queued_caller.terminal);
    assert_prompt_saved(&setup, &primary).await;
    let saved_steer = reopened_operation(&setup, steer.operation).await;
    assert_eq!(saved_steer.stage, ProviderOperationStage::Terminal);
    assert_eq!(saved_steer.effect, ProviderOperationEffect::Applied);
    assert_eq!(
        saved_steer.reconciliation_state,
        ProviderReconciliationState::Confirmed
    );
    assert_eq!(saved_steer.terminal_stop_reason, None);
    check_reopened_operation(
        &setup,
        queued.operation,
        ProviderOperationStage::MayHaveDispatched,
        ProviderOperationEffect::Unknown,
        ProviderReconciliationState::Unresolved,
    )
    .await;

    let turn_id = primary.turn.0.to_string();
    let settle_order: Vec<_> = replay
        .snapshot
        .iter()
        .filter_map(|entry| match &entry.event {
            SessionEvent::InputAccepted {
                input_id,
                turn_id: credited_turn,
            } if input_id == &steer.input && credited_turn == &turn_id => Some("steer accepted"),
            SessionEvent::TurnEnded {
                turn_id: ended_turn,
                outcome:
                    TurnOutcome::Ended {
                        stop_reason: StopReason::EndTurn,
                        local_cause: None,
                    },
            } if ended_turn == &turn_id => Some("primary ended"),
            _ => None,
        })
        .collect();
    assert_eq!(settle_order, ["steer accepted", "primary ended"]);

    assert_eq!(
        setup.script.finish_prompt(queued_authorization.incarnation),
        Some(queued_authorization)
    );
    assert_prompt_end(
        &queued,
        queued_caller
            .terminal
            .await
            .expect("queued prompt settles on its own reply"),
    );
    assert_prompt_saved(&setup, &queued).await;
    setup.door.shutdown().await;
}

async fn assert_prompt_saved(setup: &ScriptedSession, input: &OwnerInput) {
    let saved = reopened_operation(setup, input.operation).await;
    assert_eq!(saved.stage, ProviderOperationStage::Terminal);
    assert_eq!(saved.effect, ProviderOperationEffect::Applied);
    assert_eq!(
        saved.reconciliation_state,
        ProviderReconciliationState::Confirmed
    );
    assert_eq!(
        saved.terminal_stop_reason,
        Some(ProviderPromptStopReason::EndTurn)
    );
}

#[tokio::test]
async fn scripted_unattributed_running_keeps_queued_and_offered_requests_uncredited_across_stale_run_and_session_request()
 {
    let hold_next_prompt_take = Arc::new(AtomicBool::new(false));
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        hold_next_prompt_take: hold_next_prompt_take.clone(),
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let run = live_generation(&owner);
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup
        .script
        .run_events(incarnation)
        .expect("live run's event port");
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();

    send_activity(&events, run, ObservedRunActivity::Running).await;
    replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    assert_eq!(
        setup.hub.live_state(&board).await.unwrap(),
        SessionState::Running
    );
    assert_unattributed_running(&owner.snapshots().borrow());
    let queued = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let mut queued_caller = start_delivery(
        &owner,
        queued.clone(),
        SessionOwnerCommand::Prompt {
            input: queued.clone(),
            admission: PromptAdmission::Queue,
        },
    )
    .await;
    assert_eq!(
        queued_caller.accepted.await.unwrap(),
        InputAcceptance::Queued
    );

    let direct = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let refused = owner
        .admit(prompt(&direct))
        .await
        .expect_err("a direct prompt requires idle activity");
    assert!(
        matches!(
            refused,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
                    EffectInProgress::TurnInProgress
                )),
                ..
            }
        ),
        "{refused:?}"
    );
    let refused = owner
        .admit(SessionOwnerCommand::Set {
            input: InputId::generate(),
            setting: OwnerSetting {
                change: RunAttempt {
                    generation: run,
                    attempt: SettingApplication(Uuid::now_v7()),
                },
                kind: ProviderSettingKind::Mode,
            },
            value: SettingValueId("plan".into()),
            expected_model: None,
        })
        .await
        .expect_err("a live setting change requires idle activity");
    assert!(
        matches!(
            refused,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(
                    SessionOwnerRefusal::SettingEffectInProgress(
                        SettingEffectInProgress::PromptInProgress
                    )
                ),
                ..
            }
        ),
        "{refused:?}"
    );

    let stale = SessionGeneration::from_number(run.number() - 1);
    assert_eq!(
        events
            .send(SessionLifecycleFact::ObservedActivity {
                run: stale,
                activity: ObservedRunActivity::Idle
            })
            .await,
        Err(EventRefusal::Retired)
    );
    let actor = ProviderIdentity::from(setup.target.clone());
    refuse_session_request(ApprovalContext {
        scope: ExactScope::Session {
            run: TransportRun {
                incarnation,
                generation: run,
            },
        },
        context: ExternalProviderApprovalContext {
            requester: actor.clone(),
            approver: actor,
            target: setup.target.clone(),
            operation_id: OperationId::try_from(Uuid::now_v7().to_string()).unwrap(),
            binding_generation: setup.fixture.binding.generation.clone(),
            binding_retirement: CancellationToken::new(),
            owner_scope: None,
        },
    })
    .await;
    replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    assert_eq!(
        setup.hub.live_state(&board).await.unwrap(),
        SessionState::Running
    );
    let snapshot = owner.snapshots().borrow().clone();
    assert_unattributed_running(&snapshot);
    assert!(
        snapshot
            .queue
            .iter()
            .any(|entry| entry.input == queued && !entry.started)
    );
    assert!(
        observations(&mut setup).is_empty(),
        "no prompt take or cancel while only unattributed work is running"
    );
    assert_pending(&mut queued_caller.terminal);
    let waiting = reopened_operation(&setup, queued.operation).await;
    assert_eq!(waiting.stage, ProviderOperationStage::Admitted);
    assert_eq!(waiting.terminal_stop_reason, None);

    send_activity(&events, run, ObservedRunActivity::Idle).await;
    let queued_authorization =
        exact_prompt_take(&mut setup.observations, incarnation, &queued).await;
    assert_eq!(
        setup.script.finish_prompt(incarnation),
        Some(queued_authorization)
    );
    assert_prompt_end(&queued, queued_caller.terminal.await.unwrap());
    assert_prompt_saved(&setup, &queued).await;

    hold_next_prompt_take.store(true, Ordering::SeqCst);
    let offered = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let mut offered_caller = start_delivery(&owner, offered.clone(), prompt(&offered)).await;
    let authorization = exact_prompt_offer(&mut setup.observations, incarnation, &offered).await;
    assert_eq!(
        setup.observations.recv().await,
        Some(ScriptObservation::PromptHeld(authorization.clone()))
    );
    send_activity(&events, run, ObservedRunActivity::Running).await;
    let running = replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    assert_eq!(
        setup.hub.live_state(&board).await.unwrap(),
        SessionState::Running
    );
    assert_unattributed_running(&owner.snapshots().borrow());
    assert!(running.snapshot.iter().all(|entry| !matches!(
        &entry.event,
        SessionEvent::TurnStarted { input_id, .. } | SessionEvent::InputAccepted { input_id, .. }
            if input_id == &offered.input
    )));
    assert_pending(&mut offered_caller.accepted);
    assert_pending(&mut offered_caller.terminal);
    assert!(observations(&mut setup).is_empty());

    send_activity(&events, run, ObservedRunActivity::Idle).await;
    replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    assert_eq!(
        setup.hub.live_state(&board).await.unwrap(),
        SessionState::Idle
    );
    owner
        .report_event(OwnerEvent::Dispatch(
            setup.script.take_held_prompt(&authorization),
        ))
        .unwrap();
    assert_eq!(
        setup.observations.recv().await,
        Some(ScriptObservation::PromptTaken(authorization.clone()))
    );
    assert_eq!(
        offered_caller.accepted.await.unwrap(),
        InputAcceptance::Started
    );
    assert_eq!(setup.script.finish_prompt(incarnation), Some(authorization));
    assert_prompt_end(&offered, offered_caller.terminal.await.unwrap());
    assert_prompt_saved(&setup, &offered).await;
    setup.door.shutdown().await;
}
