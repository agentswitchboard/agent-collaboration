//! Settlement through the owner door when the harness supplies incomplete evidence.
use super::*;
use crate::session_owner_publication::rebase_baseline_for_test;
use collaboration_protocol::ProviderPromptStopReason;
use provider_session_machines::{
    ProviderSessionActivity, ProviderSettingKind, SessionGeneration,
    harness_lifecycle::{EventRefusal, ObservedRunActivity},
    session_owner::{
        ApprovalContext, CancelDrainReport, CloseRequest, DispatchAuthorization, EffectInProgress,
        ExactScope, OwnerEvent, OwnerSetting, SessionOwnerRefusal, SessionOwnerRejection,
        SessionSnapshot, SettingEffectInProgress,
    },
    session_setting_machine::{SettingApplication, SettingValueId},
};
use script::{
    ScriptedSetting, assert_pending, assert_prompt_end, exact_prompt_offer, exact_prompt_take,
    refuse_session_request, replay_after_stream_marker, send_activity,
};
use std::sync::atomic::{AtomicBool, Ordering};
use switchboard_session_store::ProviderOperationRecord;

fn live_generation(owner: &SessionOwnerAddress) -> SessionGeneration {
    let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
        panic!("restored session")
    };
    generation
}

fn prompt(input: &OwnerInput) -> SessionOwnerCommand {
    SessionOwnerCommand::Prompt {
        input: input.clone(),
        admission: PromptAdmission::Direct,
    }
}

fn observations(setup: &mut ScriptedSession) -> Vec<ScriptObservation> {
    std::iter::from_fn(|| setup.observations.try_recv().ok()).collect()
}

#[tokio::test]
async fn scripted_unknown_setting_never_reports_applied_and_holds_prompts() {
    use provider_session_machines::session_setting_machine::SessionSettingRefusal;
    use state_machine_core::{RefusalTag, TransitionError};

    let mut setup = ScriptedSession::load_saved(ScriptControls {
        setting: ScriptedSetting::UnknownReply,
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let generation = live_generation(&owner);
    let initial_mode = reopened_requested_mode(&setup).await;
    assert_ne!(initial_mode.as_deref(), Some("plan"));

    let operation = Uuid::now_v7();
    let setting = OwnerSetting {
        change: RunAttempt {
            generation,
            attempt: SettingApplication(operation),
        },
        kind: ProviderSettingKind::Mode,
    };
    let id = InputId::generate();
    owner.expect_confirmed_mode(setting, "plan".into());
    let result = owner
        .settle(
            operation,
            SessionOwnerCommand::Set {
                input: id.clone(),
                setting,
                value: SettingValueId("plan".into()),
                expected_model: None,
            },
        )
        .await
        .expect("settled setting");
    assert_eq!(
        result.reply,
        SessionOwnerReply::SettingFinished {
            setting,
            remote: RemoteEffect::Unknown,
            saved: false
        }
    );
    let input = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let error = owner.admit(prompt(&input)).await.expect_err("prompt held");
    assert!(
        matches!(
            error,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved),
                ..
            }
        ),
        "{error:?}"
    );
    let seen = observations(&mut setup);
    assert!(
        matches!(seen.as_slice(), [ScriptObservation::SettingTaken(auth)]
            if auth.input_id == id && auth.run == generation),
        "{seen:?}"
    );
    assert!(owner.snapshots().borrow().settings_block_input);
    let error = owner
        .admit(SessionOwnerCommand::AcceptSettings { generation })
        .await
        .expect_err("accept cannot resolve an unknown setting outcome");
    let OwnerDoorError::Refused {
        rejection:
            SessionOwnerRejection::Refused(SessionOwnerRefusal::Cell(TransitionError::Domain(refusal))),
        ..
    } = error
    else {
        panic!("expected a setting refusal, got {error:?}");
    };
    assert_eq!(
        refusal.refusal_tag(),
        SessionSettingRefusal::OutcomeUnknown.refusal_tag()
    );
    assert!(owner.snapshots().borrow().settings_block_input);

    let second = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let error = owner
        .admit(prompt(&second))
        .await
        .expect_err("prompt still held");
    assert!(
        matches!(
            error,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved),
                ..
            }
        ),
        "{error:?}"
    );
    assert!(owner.snapshots().borrow().settings_block_input);
    assert_eq!(observations(&mut setup), Vec::<ScriptObservation>::new());
    let reopened_mode = reopened_requested_mode(&setup).await;
    assert_eq!(reopened_mode, initial_mode);
    assert_ne!(reopened_mode.as_deref(), Some("plan"));
    setup.door.shutdown().await;
}

async fn reopened_requested_mode(setup: &ScriptedSession) -> Option<String> {
    ProviderOperationStore::open(&setup.fixture.path)
        .await
        .expect("reopen the session store")
        .session_record(&setup.target)
        .await
        .expect("read retained session")
        .expect("saved session remains available")
        .resume
        .requested_mode
}

#[tokio::test]
async fn scripted_close_not_offered_retires_locally_without_claiming_closed() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        close_not_offered: true,
        ..Default::default()
    })
    .await;
    let run = record_close(&setup).await;
    let command = SessionOwnerCommand::Close {
        generation: run.generation,
        attempt: run.attempt,
    };

    check_local_close(
        &setup,
        run,
        command,
        CloseOutcome::NotEnqueued,
        SessionState::Unloaded,
    )
    .await;
    assert_eq!(
        observations(&mut setup),
        [
            ScriptObservation::CloseNotOffered(run),
            ScriptObservation::Retired(run.generation),
        ]
    );
    setup.door.shutdown().await;
}

/// Pins the Router's local retirement when capability is absent. The harness
/// receives no close request, so this path supplies no provider refusal evidence.
#[tokio::test]
async fn scripted_router_only_close_without_provider_capability_closes_locally_without_calling_provider()
 {
    let mut setup = ScriptedSession::load_saved(ScriptControls::default()).await;
    let run = record_close(&setup).await;
    let command = SessionOwnerCommand::CloseWithCapability(CloseRequest {
        run,
        provider_supports_close: false,
    });

    check_local_close(
        &setup,
        run,
        command,
        CloseOutcome::RouterOnly,
        SessionState::Closed,
    )
    .await;
    assert_eq!(
        observations(&mut setup),
        [ScriptObservation::Retired(run.generation)]
    );
    setup.door.shutdown().await;
}

async fn record_close(setup: &ScriptedSession) -> RunAttempt<CloseAttempt> {
    let operation = record_operation(
        &setup.fixture,
        &setup.target,
        ProviderOperationKind::ConversationClose,
    )
    .await;
    RunAttempt {
        generation: live_generation(&setup.owner()),
        attempt: CloseAttempt(operation),
    }
}

async fn check_local_close(
    setup: &ScriptedSession,
    run: RunAttempt<CloseAttempt>,
    command: SessionOwnerCommand,
    outcome: CloseOutcome,
    state: SessionState,
) {
    let owner = setup.owner();
    let operation = run.attempt.0;
    let result = owner
        .settle(operation, command)
        .await
        .expect("close settles");
    assert_eq!(
        result.reply,
        SessionOwnerReply::CloseFinished { run, outcome }
    );
    assert_eq!(outcome.remote_effect(), RemoteEffect::None);
    owner
        .snapshots()
        .wait_for(|s| s.projection.state == state && s.publication == PublicationStatus::Current)
        .await
        .expect("close published");
    let target = ProviderIdentity::session_to_board(&setup.target).unwrap();
    assert_eq!(setup.hub.state(target).await.unwrap(), state);
    check_reopened_operation(
        setup,
        operation,
        ProviderOperationStage::Terminal,
        ProviderOperationEffect::None,
        ProviderReconciliationState::Confirmed,
    )
    .await;
}

async fn held_prompt(
    setup: &mut ScriptedSession,
    owner: &SessionOwnerAddress,
) -> (
    OwnerInput,
    DispatchAuthorization,
    oneshot::Receiver<OwnedSettlement>,
) {
    let input = setup.input(owner, TurnId(Uuid::now_v7())).await;
    let caller = start_delivery(owner, input.clone(), prompt(&input)).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let taken = exact_prompt_take(&mut setup.observations, incarnation, &input).await;
    (input, taken, caller.terminal)
}

async fn check_reopened_operation(
    setup: &ScriptedSession,
    operation: Uuid,
    stage: ProviderOperationStage,
    effect: ProviderOperationEffect,
    reconciliation: ProviderReconciliationState,
) {
    let saved = reopened_operation(setup, operation).await;
    assert_eq!(
        (saved.stage, saved.effect, saved.reconciliation_state),
        (stage, effect, reconciliation)
    );
}

async fn reopened_operation(setup: &ScriptedSession, operation: Uuid) -> ProviderOperationRecord {
    let id = OperationId::try_from(operation.to_string()).unwrap();
    ProviderOperationStore::open(&setup.fixture.path)
        .await
        .expect("reopen SQLite operation store")
        .inspect(&id)
        .await
        .expect("inspect reopened operation")
        .expect("reopened operation")
}

#[tokio::test]
async fn scripted_late_cancel_answer_after_normal_turn_end_never_shows_interrupted() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        hold_cancel_drain: true,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let (input, taken, terminal) = held_prompt(&mut setup, &owner).await;
    let cancel = owner.cancel_turn(input.generation, input.turn);
    tokio::pin!(cancel);
    let begun = tokio::select! {
        answer=&mut cancel=>panic!("cancel finished before its drain: {answer:?}"),
        event=setup.observations.recv()=>event,
    };
    let Some(ScriptObservation::CancelBegun(auth)) = begun else {
        panic!("expected cancel drain: {begun:?}")
    };
    assert_eq!(auth.incarnation, taken.incarnation);
    assert_eq!(auth.run, input.generation);
    assert_eq!(
        setup.script.finish_prompt(taken.incarnation),
        Some(taken.clone())
    );
    let result = terminal.await.expect("prompt settled before interrupt");
    assert!(result.saved);
    let SessionOwnerReply::PromptCompleted {
        input: finished,
        completion,
    } = result.reply
    else {
        panic!("normal completion lost")
    };
    assert_eq!(finished, input);
    assert_eq!(completion.stop_reason, StopReason::EndTurn);
    assert_eq!(owner.snapshots().borrow().turn, SessionTurn::Idle);
    assert_eq!(
        setup.script.finish_cancel_drain(taken.incarnation),
        Some(auth.clone())
    );
    assert!(matches!(cancel.await, Ok(Ok(CancelDrainReport::Drained))));
    assert_eq!(
        observations(&mut setup),
        [ScriptObservation::CancelSent(auth)]
    );
    owner
        .snapshots()
        .wait_for(|s| s.publication == PublicationStatus::Current)
        .await
        .unwrap();
    assert_eq!(owner.snapshots().borrow().turn, SessionTurn::Idle);
    check_reopened_operation(
        &setup,
        input.operation,
        ProviderOperationStage::Terminal,
        ProviderOperationEffect::Applied,
        ProviderReconciliationState::Confirmed,
    )
    .await;
    let target = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let replay = setup.hub.attach(target).await.unwrap();
    let endings: Vec<_> = replay
        .snapshot
        .iter()
        .filter_map(|entry| match &entry.event {
            SessionEvent::TurnEnded {
                turn_id, outcome, ..
            } => Some((turn_id, outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(
        endings,
        vec![(
            &input.turn.0.to_string(),
            &TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None
            }
        )]
    );
    setup.door.shutdown().await;
}

#[tokio::test]
async fn scripted_bridge_loss_after_writer_take_keeps_input_unknown_never_not_sent() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        drop_bridge_on_give_up: true,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let (input, taken, terminal) = held_prompt(&mut setup, &owner).await;
    force_owner_failure(&owner, input.generation).await;
    assert_eq!(
        setup.observations.recv().await,
        Some(ScriptObservation::OwnerGivenUp {
            incarnation: taken.incarnation,
            asked: BTreeSet::from([input.input.clone()]),
            evidence: BTreeMap::from([(
                input.input.clone(),
                OwnerInputEvidence::NoEvidence { slots: vec![] }
            )])
        })
    );
    let Some(ScriptObservation::Bound(replacement)) = setup.observations.recv().await else {
        panic!("replacement missing")
    };
    assert_ne!(replacement.incarnation, taken.incarnation);
    let reply = terminal.await.expect("recovery settled the taken input");
    assert!(!reply.saved);
    assert_eq!(
        reply.reply,
        SessionOwnerReply::InputFinished {
            input: input.clone(),
            remote: RemoteEffect::Unknown
        }
    );
    assert_eq!(setup.owner().snapshots().borrow().owner, replacement);
    assert!(
        !observations(&mut setup)
            .iter()
            .any(|event| matches!(event, ScriptObservation::Bound(_)))
    );
    check_reopened_operation(
        &setup,
        input.operation,
        ProviderOperationStage::MayHaveDispatched,
        ProviderOperationEffect::Unknown,
        ProviderReconciliationState::Unresolved,
    )
    .await;
    setup.door.shutdown().await;
}

#[tokio::test]
async fn scripted_received_only_prompt_never_shows_started_applied_closed_or_interrupted() {
    let mut setup = ScriptedSession::load_saved(ScriptControls {
        work: ScriptedWork::ReceivedOnly,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let input = setup.input(&owner, TurnId(Uuid::now_v7())).await;
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let events = setup.script.run_events(incarnation).unwrap();
    let original_epoch = replay_after_stream_marker(&setup.hub, &board, &events, input.generation)
        .await
        .epoch;

    let caller = start_delivery(&owner, input.clone(), prompt(&input)).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Unknown);
    let result = caller.terminal.await.expect("received-only prompt settles");
    assert_eq!(
        result.reply,
        SessionOwnerReply::InputFinished {
            input: input.clone(),
            remote: RemoteEffect::Unknown,
        }
    );
    let seen = observations(&mut setup);
    assert!(
        matches!(seen.as_slice(), [
        ScriptObservation::PromptOffered(offered),
        ScriptObservation::PromptReceived(received),
    ] if offered == received && received.input_id == input.input
        && received.run == input.generation && received.incarnation == incarnation),
        "{seen:?}"
    );
    let saved = reopened_operation(&setup, input.operation).await;
    assert_eq!(saved.stage, ProviderOperationStage::Terminal);
    assert_eq!(saved.effect, ProviderOperationEffect::Unknown);
    assert_eq!(
        saved.reconciliation_state,
        ProviderReconciliationState::Unresolved
    );
    assert_eq!(saved.terminal_stop_reason, None);

    let replay = replay_after_stream_marker(&setup.hub, &board, &events, input.generation).await;
    assert_eq!(replay.epoch, original_epoch);
    assert_eq!(setup.hub.state(board).await.unwrap(), SessionState::Idle);
    assert_eq!(owner.snapshots().borrow().turn, SessionTurn::Idle);
    assert!(replay.snapshot.iter().all(|entry| !matches!(
        entry.event,
        SessionEvent::TurnStarted { .. }
            | SessionEvent::TurnEnded { .. }
            | SessionEvent::StateChanged {
                state: SessionState::Closed
            }
    )));
    setup.door.shutdown().await;
}

#[tokio::test]
async fn scripted_running_without_turn_id_shows_running_without_inventing_a_turn() {
    let setup = ScriptedSession::load_saved(ScriptControls::default()).await;
    let owner = setup.owner();
    let run = live_generation(&owner);
    let events = setup
        .script
        .run_events(owner.snapshots().borrow().owner.incarnation)
        .unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();

    send_activity(&events, run, ObservedRunActivity::Running).await;
    let replay = replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    let snapshot = owner.snapshots().borrow().clone();
    assert_unattributed_running(&snapshot);
    assert_eq!(snapshot.activity(), ProviderSessionActivity::Running);
    assert_eq!(
        setup.hub.state(board.clone()).await.unwrap(),
        SessionState::Running
    );
    assert_eq!(
        replay
            .snapshot
            .iter()
            .filter(|entry| matches!(
                entry.event,
                SessionEvent::StateChanged {
                    state: SessionState::Running
                }
            ))
            .count(),
        1
    );
    assert!(
        replay
            .snapshot
            .iter()
            .all(|entry| !matches!(entry.event, SessionEvent::TurnStarted { .. }))
    );
    let baseline = rebase_baseline_for_test(snapshot).expect("rebase stays a rebase");
    assert!(baseline.turn_running);
    assert_eq!(baseline.active_turn_id, None);

    send_activity(&events, run, ObservedRunActivity::Idle).await;
    replay_after_stream_marker(&setup.hub, &board, &events, run).await;
    assert_eq!(setup.hub.state(board).await.unwrap(), SessionState::Idle);
    assert!(!owner.snapshots().borrow().unattributed_running);
    setup.door.shutdown().await;
}

fn assert_unattributed_running(snapshot: &SessionSnapshot) {
    assert_eq!(snapshot.projection.state, SessionState::Running);
    assert_eq!(snapshot.turn, SessionTurn::Idle);
    assert!(snapshot.unattributed_running);
    assert_eq!(snapshot.foreground, None);
}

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
    // The store lane has committed the primary and the later queue mark. Bound the
    // remaining mailbox hand-off while leaving ManualClock deadlines untouched.
    let steer_result = settled_after_store_barrier(&mut steer_caller.terminal).await;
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

    let events = setup
        .script
        .run_events(primary_authorization.incarnation)
        .unwrap();
    let replay = replay_after_stream_marker(&setup.hub, &board, &events, primary.generation).await;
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

async fn settled_after_store_barrier(
    receipt: &mut oneshot::Receiver<OwnedSettlement>,
) -> OwnedSettlement {
    for _ in 0..1_024 {
        match receipt.try_recv() {
            Ok(settlement) => return settlement,
            Err(oneshot::error::TryRecvError::Empty) => tokio::task::yield_now().await,
            Err(error) => panic!("credited steer lost its terminal receipt: {error}"),
        }
    }
    panic!("credited steer did not settle after the primary and later queue mark");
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
        setup.hub.state(board.clone()).await.unwrap(),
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
        setup.hub.state(board.clone()).await.unwrap(),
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
        setup.hub.state(board.clone()).await.unwrap(),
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
    assert_eq!(setup.hub.state(board).await.unwrap(), SessionState::Idle);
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
