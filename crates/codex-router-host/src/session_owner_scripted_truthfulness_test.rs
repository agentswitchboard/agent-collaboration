//! Settlement through the owner door when the harness supplies incomplete evidence.
use super::*;
use provider_session_machines::{
    ProviderSettingKind, SessionGeneration,
    session_owner::{
        CancelDrainReport, CloseRequest, DispatchAuthorization, OwnerSetting, SessionOwnerRefusal,
        SessionOwnerRejection,
    },
    session_setting_machine::{SettingApplication, SettingValueId},
};
use script::ScriptedSetting;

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
    let seen = observations(setup);
    let [
        ScriptObservation::PromptOffered(offered),
        ScriptObservation::PromptTaken(taken),
    ] = seen.as_slice()
    else {
        panic!("expected one writer take: {seen:?}")
    };
    assert_eq!(taken, offered);
    assert_eq!(taken.input_id, input.input);
    assert_eq!(
        taken.incarnation,
        owner.snapshots().borrow().owner.incarnation
    );
    assert_eq!(taken.run, input.generation);
    (input, taken.clone(), caller.terminal)
}

async fn check_reopened_operation(
    setup: &ScriptedSession,
    operation: Uuid,
    stage: ProviderOperationStage,
    effect: ProviderOperationEffect,
    reconciliation: ProviderReconciliationState,
) {
    let id = OperationId::try_from(operation.to_string()).unwrap();
    let mut store = ProviderOperationStore::open(&setup.fixture.path)
        .await
        .unwrap();
    let saved = store
        .inspect(&id)
        .await
        .unwrap()
        .expect("reopened operation");
    assert_eq!(
        (saved.stage, saved.effect, saved.reconciliation_state),
        (stage, effect, reconciliation)
    );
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
