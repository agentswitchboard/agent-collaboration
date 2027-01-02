use super::*;
use crate::session_lifecycle_machine::SessionLifecycle;
use crate::session_owner::FastReadback;
use crate::session_owner::{
    EffectOutcome, OwnerEvent, OwnerMailboxEvent, PublicationBatch, PublicationFact, RemoteEffect,
    SessionOwnerCommand, SessionOwnerMachine, SessionOwnerReply, SessionOwnerState,
    SessionPublication, SessionStoreResult,
    tests::{
        apply, authorization, command, end_turn, enqueue_prompt, fresh, input, mark_prompt,
        restore_live, send_prompt,
    },
};
use crate::session_owner::{ProviderWireFailure, ProviderWireFailureKind};
use crate::session_setting_machine::SettingValueId;
use crate::{
    ModelReasoningMetadata, ModelReasoningUnknown, ProviderConfigOption, ProviderConfigValue,
    ProviderModeObservation, ProviderSettingChoice, ProviderSettingKind,
    ProviderSettingsCatalogRecord,
};
use session_event_model::{TurnLostReason, TurnOutcome};

fn advertised_record(
    current_mode: &str,
    reasoning: ModelReasoningUnknown,
) -> ProviderSettingsCatalogRecord {
    ProviderSettingsCatalogRecord {
        current_mode: Some(current_mode.into()),
        mode_observation: ProviderModeObservation::Unconfirmed,
        modes: vec![ProviderSettingChoice {
            value: current_mode.into(),
            label: format!("Fixture {current_mode}"),
        }],
        config_options: vec![ProviderConfigOption {
            id: "fast".into(),
            name: "Fast".into(),
            category: Some(ProviderSettingKind::Fast),
            current_value: ProviderConfigValue::Boolean(true),
            choices: Vec::new(),
        }],
        model_reasoning: ModelReasoningMetadata::Unknown(reasoning),
    }
}

#[test]
fn applied_setting_rebuilds_the_entire_catalogue_record() {
    let record = advertised_record("agent", ModelReasoningUnknown::UnsupportedSource);
    let provider_catalogue = ProviderSettingsCatalog::from_record(record.clone());
    let provider_record = provider_catalogue.into_record();
    let value = SettingValueId("agent".into());
    let incoming = SettingObservation::AppliedWithReadback(Box::new(SettingReadback {
        value: value.clone(),
        catalogue: Arc::clone(&provider_record),
        fast: FastReadback::Off,
        mode_reason: None,
    }));

    let SettingObservation::AppliedWithReadback(rebuilt) = wrap_setting_catalogue(incoming) else {
        panic!("applied readback must remain applied");
    };

    assert_eq!(rebuilt.value, value);
    assert_eq!(&**rebuilt.catalogue, &record);
    assert!(std::ptr::eq(&**rebuilt.catalogue, provider_record.as_ref()));
}

#[test]
fn refused_setting_rebuilds_the_entire_catalogue_record() {
    let record = advertised_record("plan", ModelReasoningUnknown::Malformed);
    let provider_catalogue = ProviderSettingsCatalog::from_record(record.clone());
    let provider_record = provider_catalogue.into_record();
    let value = SettingValueId("on".into());
    let incoming = SettingObservation::Refused {
        current: Some(value.clone()),
        catalogue: Some(Arc::clone(&provider_record)),
    };

    let SettingObservation::Refused {
        current,
        catalogue: Some(rebuilt),
    } = wrap_setting_catalogue(incoming)
    else {
        panic!("refusal must retain its catalogue");
    };

    assert_eq!(current, Some(value));
    assert_eq!(&**rebuilt, &record);
    assert!(std::ptr::eq(&**rebuilt, provider_record.as_ref()));
}

fn offer_steer(
    state: &mut SessionOwnerState,
    prompt: &OwnerInput,
    number: u64,
) -> (OwnerInput, DispatchAuthorization) {
    let steer = OwnerInput {
        turn: prompt.turn,
        ..input(prompt.generation, number)
    };
    command(
        state,
        SessionOwnerCommand::Steer {
            input: steer.clone(),
            supported: true,
            origin: SteerOrigin::Named,
        },
    );
    let effects = apply(
        state,
        OwnerEvent::Store(SessionStoreResult::SteerDispatch {
            input: steer.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    (steer, authorization(&effects))
}

fn assert_rejected_unchanged(state: &SessionOwnerState, result: DispatchResult) {
    let mut machine = SessionOwnerMachine {
        state: state.clone(),
    };
    let event = OwnerMailboxEvent {
        owner: state.snapshot().owner,
        event: OwnerEvent::Dispatch(result),
    };
    assert!(matches!(
        machine.handle(event, 0),
        Err(OwnerRejection::IgnoredLate)
    ));
    assert_eq!(&machine.state, state);
}

#[test]
fn received_steer_settles_unknown_without_crediting_it_or_ending_the_prompt() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    let primary = send_prompt(&mut state, &prompt);
    let (steer, key) = offer_steer(&mut state, &prompt, 3);

    let effects = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Received(key.clone())),
    );

    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputFinished {
            input: steer,
            remote: RemoteEffect::Unknown
        }))
    );
    assert!(state.steer.is_none());
    assert_eq!(state.snapshot().foreground, Some(prompt));
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::SteerSubmitted(_) | OwnerEffect::Publish(_)
    )));
    assert_rejected_unchanged(&state, DispatchResult::Taken(key));
    end_turn(&mut state, primary);
}

#[test]
fn received_while_revoking_retires_provisional_turn_without_sending_cancel() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    enqueue_prompt(&mut state, &prompt);
    let key = authorization(&apply(&mut state, mark_prompt(&prompt)));
    let cancel = command(
        &mut state,
        SessionOwnerCommand::CancelTurn {
            generation: run.generation,
            turn: prompt.turn,
        },
    );
    assert!(cancel.contains(&OwnerEffect::Revoke {
        authorization: key.clone(),
        reason: RevokeReason::Cancelled
    }));

    let effects = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Received(key.clone())),
    );

    assert!(
        effects.contains(&OwnerEffect::CallbackMembership(TurnMembership::End {
            run: run.generation,
            turn: prompt.turn
        }))
    );
    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputFinished {
            input: prompt,
            remote: RemoteEffect::Unknown
        }))
    );
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::PromptTaken(_) | OwnerEffect::DrainCancel(_) | OwnerEffect::Publish(_)
    )));
    assert_eq!(state.turn(), SessionTurn::Idle);
    assert_rejected_unchanged(&state, DispatchResult::Revoked(key));
}

fn confirmed_completion() -> crate::session_owner::PromptCompletion {
    crate::session_owner::PromptCompletion {
        stop_reason: session_event_model::StopReason::EndTurn,
        local_cause: None,
        response: String::new(),
    }
}

fn combined(primary: &DispatchAuthorization, credits: &[&DispatchAuthorization]) -> DispatchResult {
    DispatchResult::InputsFinished {
        primary: primary.clone(),
        outcome: WireOutcome::Confirmed(confirmed_completion()),
        credited: credits
            .iter()
            .map(|key| ((*key).clone(), WireOutcome::Confirmed(())))
            .collect(),
    }
}

#[test]
fn received_after_take_and_invalid_credits_leave_the_exact_authorizations_usable() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    let primary = send_prompt(&mut state, &prompt);
    let (steer, key) = offer_steer(&mut state, &prompt, 3);
    assert_rejected_unchanged(&state, DispatchResult::Received(primary.clone()));
    assert_rejected_unchanged(&state, combined(&primary, &[&key]));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    assert_rejected_unchanged(&state, DispatchResult::Received(key.clone()));
    assert_rejected_unchanged(
        &state,
        DispatchResult::InputsFinished {
            primary: primary.clone(),
            outcome: WireOutcome::Refused,
            credited: vec![(key.clone(), WireOutcome::Confirmed(()))],
        },
    );
    let unknown = DispatchAuthorization {
        authorization_seq: key.authorization_seq + 1,
        ..key.clone()
    };
    for credits in [
        vec![&primary],
        vec![&unknown],
        vec![&key, &key],
        vec![&key, &unknown],
    ] {
        assert_rejected_unchanged(&state, combined(&primary, &credits));
    }
    let effects = apply(
        &mut state,
        OwnerEvent::Dispatch(combined(&primary, &[&key])),
    );
    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::PromptCompleted {
            input: prompt,
            completion: confirmed_completion(),
        }))
    );
    assert!(
        effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputFinished {
            input: steer,
            remote: RemoteEffect::Applied,
        }))
    );
}

#[test]
fn previous_prompt_cannot_credit_a_steer_on_the_provider_started_turn() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    let primary = send_prompt(&mut state, &prompt);
    let (_, first) = offer_steer(&mut state, &prompt, 3);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(first.clone())),
    );
    let successor = input(run.generation, 4);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SteerStartedNewTurn {
            authorization: first,
            turn: successor.turn,
        }),
    );
    let (_, key) = offer_steer(&mut state, &successor, 5);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );

    assert_rejected_unchanged(&state, combined(&primary, &[&key]));
    apply(&mut state, OwnerEvent::Dispatch(combined(&primary, &[])));
    assert_eq!(
        state.turn(),
        SessionTurn::Running {
            turn: successor.turn
        }
    );
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SteerFinished {
            authorization: key,
            outcome: WireOutcome::Confirmed(()),
        }),
    );
}

#[test]
fn current_prompt_cannot_credit_a_still_pending_steer_from_an_ended_turn() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let prompt = input(run.generation, 2);
    let primary = send_prompt(&mut state, &prompt);
    let (_, key) = offer_steer(&mut state, &prompt, 3);
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    end_turn(&mut state, primary);
    let successor = send_prompt(&mut state, &input(run.generation, 4));

    assert_rejected_unchanged(&state, combined(&successor, &[&key]));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SteerFinished {
            authorization: key,
            outcome: WireOutcome::Confirmed(()),
        }),
    );
    end_turn(&mut state, successor);
}

/// A session with one prompt on the wire, after the agent has refused it with `kind`.
fn after_a_refused_prompt(
    kind: ProviderWireFailureKind,
) -> (
    SessionOwnerState,
    crate::SessionGeneration,
    Vec<OwnerEffect>,
) {
    let mut owner = fresh();
    let run = restore_live(&mut owner, 1);
    let first = input(run.generation, 2);
    let sent = send_prompt(&mut owner, &first);
    let effects = apply(
        &mut owner,
        OwnerEvent::Dispatch(DispatchResult::PromptFailed {
            authorization: sent,
            failure: ProviderWireFailure {
                kind,
                code: -32_002,
                correlation_id: uuid::uuid!("01981f2b-d79c-7abc-8000-000000000009"),
            },
        }),
    );
    (owner, run.generation, effects)
}

#[test]
fn a_session_that_the_agent_has_lost_is_unloaded_and_can_be_loaded_again() {
    for (kind, remote) in [
        (ProviderWireFailureKind::SessionNotFound, RemoteEffect::None),
        (
            ProviderWireFailureKind::SessionLostDuringTurn,
            RemoteEffect::Unknown,
        ),
    ] {
        let (mut owner, lost, effects) = after_a_refused_prompt(kind);

        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                OwnerEffect::Reply(SessionOwnerReply::PromptFailed {
                    remote: told,
                    failure,
                    ..
                }) if failure.kind == kind && *told == remote
            )),
            "the sender hears what became of the prompt: {effects:?}"
        );
        assert!(!matches!(
            owner.snapshot().lifecycle,
            SessionLifecycle::Live { .. }
        ));
        let restored = restore_live(&mut owner, 3);
        assert_ne!(restored.generation, lost);
        send_prompt(&mut owner, &input(restored.generation, 4));
    }
}

#[test]
fn a_prompt_refused_for_anything_else_leaves_the_session_loaded() {
    for (kind, remote) in [
        (
            ProviderWireFailureKind::ResourceNotFound,
            RemoteEffect::None,
        ),
        (ProviderWireFailureKind::InvalidParams, RemoteEffect::None),
        (ProviderWireFailureKind::Rejected, RemoteEffect::Unknown),
    ] {
        let (mut owner, generation, effects) = after_a_refused_prompt(kind);

        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                OwnerEffect::Reply(SessionOwnerReply::PromptFailed {
                    remote: told,
                    failure,
                    ..
                }) if failure.kind == kind && *told == remote
            )),
            "the sender hears what became of the prompt ({kind:?}): {effects:?}"
        );
        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                OwnerEffect::Publish(PublicationBatch::Commit { facts, .. })
                    if facts.iter().any(|fact| matches!(
                        fact,
                        PublicationFact::Live(SessionPublication::TurnEnded {
                            generation: ended_run,
                            outcome: TurnOutcome::Lost {
                                reason: TurnLostReason::ProviderTurnFailed
                            },
                            idle: true,
                            ..
                        }) if *ended_run == generation
                    ))
            )),
            "the turn ends as ProviderTurnFailed while staying idle ({kind:?}): {effects:?}"
        );
        assert_eq!(
            owner.snapshot().lifecycle,
            SessionLifecycle::Live { generation },
            "{kind:?}"
        );
        send_prompt(&mut owner, &input(generation, 4));
    }
}
