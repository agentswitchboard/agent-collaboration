use super::*;

#[test]
fn direct_when_idle_rejects_a_busy_current_owner_without_queueing_or_steering() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let foreground = input(run.generation, 2);
    send_prompt(&mut state, &foreground);
    let prior = state.snapshot();

    let notice = input(run.generation, 3);
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::Prompt {
                input: notice,
                admission: PromptAdmission::DirectWhenIdle
            })
        ),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::EffectInProgress(EffectInProgress::TurnInProgress)
        ))
    ));
    assert_eq!(state.snapshot().queue, prior.queue);
}

#[test]
fn direct_when_idle_rejects_loading_and_uses_the_prompt_take_of_an_exact_idle_run() {
    let mut state = fresh();
    let run = open_wire(&mut state, 1);
    let notice = input(run.generation, 2);
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::Prompt {
                input: notice.clone(),
                admission: PromptAdmission::DirectWhenIdle
            })
        ),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::GenerationChanged
        ))
    ));
    apply(&mut state, restore_reply(run));
    finish_preparation(&mut state, run);
    let other_run = input(
        SessionGeneration::from_number(run.generation.number() + 1),
        3,
    );
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::Prompt {
                input: other_run,
                admission: PromptAdmission::DirectWhenIdle
            })
        ),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::GenerationChanged
        ))
    ));

    let admitted = command(
        &mut state,
        SessionOwnerCommand::Prompt {
            input: notice.clone(),
            admission: PromptAdmission::DirectWhenIdle,
        },
    );
    assert!(
        admitted.contains(&OwnerEffect::Store(SessionStoreRequest::MarkDispatch(
            TurnDispatchMark {
                input: notice.clone(),
                budget: std::time::Duration::from_secs(10)
            }
        )))
    );
    assert!(!admitted.iter().any(|effect| matches!(
        effect,
        OwnerEffect::InputQueued(_) | OwnerEffect::PromptTaken(_)
    )));
    let offered = apply(&mut state, mark_prompt(&notice));
    assert!(
        !offered
            .iter()
            .any(|effect| matches!(effect, OwnerEffect::PromptTaken(_)))
    );
    let taken = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(authorization(&offered))),
    );
    assert!(taken.contains(&OwnerEffect::PromptTaken(notice)));
}

/// `approvals/DEL-15` M4: a confirmed mode change waits for its store receipt with the turn
/// idle and the confirmed mode already published. The owner refuses an idle-only notice
/// until the receipt is recorded, and the snapshot shows it: the receipt alone, with no other
/// event, changes the snapshot a waiting notice watcher reads.
#[test]
fn a_recorded_mode_write_alone_changes_the_snapshot_a_waiting_notice_reads() {
    // Arrange: an explicit mode change, confirmed by the provider, waits for its store write.
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let setting = OwnerSetting {
        change: RunAttempt {
            generation: run.generation,
            attempt: SettingApplication(uuid(30)),
        },
        kind: ProviderSettingKind::Mode,
    };
    let plan = SettingValueId("plan".to_owned());
    let key = authorization(&command(
        &mut state,
        SessionOwnerCommand::Set {
            input: input(run.generation, 2).input,
            setting,
            value: plan.clone(),
            expected_model: None,
        },
    ));
    apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())),
    );
    let confirmed = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::SettingFinished {
            authorization: key,
            observation: SettingObservation::Applied(plan.clone()),
        }),
    );
    assert!(confirmed.contains(&OwnerEffect::Store(
        SessionStoreRequest::RecordConfirmedSetting {
            setting,
            value: plan
        }
    )));
    let before = state.snapshot();
    let notice = || {
        OwnerEvent::Command(SessionOwnerCommand::Prompt {
            input: input(run.generation, 3),
            admission: PromptAdmission::DirectWhenIdle,
        })
    };
    assert_eq!(before.turn, SessionTurn::Idle);
    assert!(before.queue.is_empty());
    assert!(before.setting_in_progress);
    assert!(matches!(
        decide(&state, notice()),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::EffectInProgress(EffectInProgress::SettingChange)
        ))
    ));

    // Act: only the store receipt arrives.
    apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::ConfirmedSetting {
            setting,
            outcome: EffectOutcome::Applied,
        }),
    );

    // Assert: the snapshot changed, and only by the setting's end: without that field the
    // two would be equal and a watcher waiting for a change would never wake.
    let after = state.snapshot();
    assert!(!after.setting_in_progress);
    assert_ne!(before, after);
    assert_eq!(
        SessionSnapshot {
            setting_in_progress: true,
            ..after
        },
        before
    );
    assert!(decide(&state, notice()).is_ok());
}

#[test]
fn pr329_limit_a_notice_offered_but_not_taken_refuses_direct_until_settling_changes_it() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let notice = input(run.generation, 2);
    command(
        &mut state,
        SessionOwnerCommand::Prompt {
            input: notice.clone(),
            admission: PromptAdmission::DirectWhenIdle,
        },
    );
    let offered = apply(&mut state, mark_prompt(&notice));
    let _offered = authorization(&offered);
    assert!(
        !offered
            .iter()
            .any(|effect| matches!(effect, OwnerEffect::PromptTaken(_)))
    );
    assert_eq!(state.snapshot().turn, SessionTurn::Idle);

    // PR 329 only fixes admission priority. Settling removes the refusal at
    // this exact mark/offer boundary when the human wins before provider take.
    let human = input(run.generation, 3);
    assert!(matches!(
        decide(
            &state,
            OwnerEvent::Command(SessionOwnerCommand::Prompt {
                input: human,
                admission: PromptAdmission::Direct,
            })
        ),
        Err(SessionOwnerRejection::Refused(
            SessionOwnerRefusal::EffectInProgress(_)
        ))
    ));
}
