use super::*;

#[test]
fn ordinary_turn_mark_carries_the_budget_of_its_exact_owner_arm() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let input = input(run.generation, 2);
    let effects = enqueue_prompt(&mut state, &input);
    let mark_budgets: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)) if mark.input == input => {
                Some(mark.budget)
            }
            _ => None,
        })
        .collect();
    let arm_budgets: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Arm {
                deadline: OwnerDeadline::DispatchMark { input: armed },
                budget,
            } if armed == &input => Some(*budget),
            _ => None,
        })
        .collect();
    assert_eq!(mark_budgets, [std::time::Duration::from_secs(10)]);
    assert_eq!(mark_budgets, arm_budgets);
}

#[test]
fn auto_queued_during_restore_steers_when_the_first_prompt_takes_wire() {
    let mut state = fresh();
    let restoring = open_wire(&mut state, 1);
    let first = input(restoring.generation, 2);
    let second = input(restoring.generation, 3);
    for pending in [&first, &second] {
        assert!(
            enqueue_prompt(&mut state, pending)
                .contains(&OwnerEffect::InputQueued(pending.clone()))
        );
    }
    apply(&mut state, restore_reply(restoring));
    let restored = finish_preparation(&mut state, restoring);
    assert!(restored.contains(&OwnerEffect::Store(
        SessionStoreRequest::MarkQueuedDispatch(first.clone())
    )));
    let first_mark = apply(&mut state, mark_prompt(&first));
    let first_authorization = authorization(&first_mark);
    assert!(first_mark.contains(&OwnerEffect::Authorize {
        authorization: first_authorization.clone(),
        work: AuthorizedWork::Prompt(first.clone()),
    }));

    let taken = apply(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::Taken(first_authorization)),
    );
    let exact_steer = OwnerInput {
        turn: first.turn,
        ..second
    };

    assert!(
        taken.contains(&OwnerEffect::Store(SessionStoreRequest::MarkSteerDispatch(
            exact_steer.clone()
        ))),
        "the second Auto input must mark a steer on the turn that took the wire: {taken:?}"
    );
    let steer_mark = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::SteerDispatch {
            input: exact_steer.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );
    let exact_authorization = authorization(&steer_mark);
    assert!(steer_mark.iter().any(|effect| matches!(effect,
        OwnerEffect::Authorize { authorization, work: AuthorizedWork::Steer { input, .. } }
            if *authorization == exact_authorization && *input == exact_steer
    )));
}

#[test]
fn unknown_prompt_offers_terminal_then_retires_the_line_known_unsent() {
    let mut state = fresh();
    let run = restore_live(&mut state, 10);
    let foreground = input(run.generation, 11);
    let authorization = send_prompt(&mut state, &foreground);
    let queued = [input(run.generation, 12), input(run.generation, 13)];
    for pending in &queued {
        command(
            &mut state,
            SessionOwnerCommand::Prompt {
                input: pending.clone(),
                admission: PromptAdmission::Queue,
            },
        );
    }

    let effects = apply_pending(
        &mut state,
        OwnerEvent::Dispatch(DispatchResult::PromptFinished {
            authorization,
            outcome: WireOutcome::Unknown,
        }),
    );

    let replies: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { reply, .. }) => {
                Some(reply.as_ref().clone())
            }
            _ => None,
        })
        .collect();
    let blocking_operation = foreground.operation;
    let mut expected = vec![SessionOwnerReply::InputFinished {
        input: foreground,
        remote: RemoteEffect::Unknown,
    }];
    expected.extend(queued.map(|input| SessionOwnerReply::InputUnsent {
        input,
        reason: RevokeReason::EarlierOutcomeUnknown {
            operation: blocking_operation,
        },
    }));
    assert_eq!(
        replies, expected,
        "terminal offers must preserve the uncertainty order"
    );
    assert!(state.snapshot().queue.is_empty());
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Store(
            SessionStoreRequest::MarkDispatch(_) | SessionStoreRequest::MarkQueuedDispatch(_)
        ) | OwnerEffect::Authorize { .. }
    )));
}

#[test]
fn selected_skill_disappearing_while_queued_or_marking_is_never_sent() {
    use session_event_model::{
        ProviderSkill, ProviderSkillScope, SelectedSkill, SkillInvocationName, SkillView,
    };

    for marking in [false, true] {
        let mut state = fresh();
        let run = restore_live(&mut state, 1);
        let skill = SkillInvocationName::new("review").expect("skill identity");
        apply(
            &mut state,
            OwnerEvent::SkillView {
                run: run.generation,
                view: SkillView::Available {
                    skills: vec![ProviderSkill {
                        invocation_name: skill.clone(),
                        description: "Review".to_owned(),
                        scope: ProviderSkillScope::Repo,
                    }],
                    errors: Vec::new(),
                }
                .into(),
            },
        );
        let foreground = (!marking).then(|| send_prompt(&mut state, &input(run.generation, 2)));
        let queued = input(run.generation, 3);
        let admitted = command(
            &mut state,
            SessionOwnerCommand::PromptWithSkills {
                input: queued.clone(),
                admission: if marking {
                    PromptAdmission::Direct
                } else {
                    PromptAdmission::Queue
                },
                selected: vec![SelectedSkill {
                    invocation_name: skill,
                }],
            },
        );
        assert_eq!(
            admitted.contains(&OwnerEffect::Store(SessionStoreRequest::MarkDispatch(
                TurnDispatchMark {
                    input: queued.clone(),
                    budget: std::time::Duration::from_secs(10)
                }
            ))),
            marking
        );
        apply(
            &mut state,
            OwnerEvent::SkillView {
                run: run.generation,
                view: SkillView::Available {
                    skills: Vec::new(),
                    errors: Vec::new(),
                }
                .into(),
            },
        );
        let mut after_removal = if let Some(foreground) = foreground {
            end_turn(&mut state, foreground)
        } else {
            apply(&mut state, mark_prompt(&queued))
        };
        assert!(!after_removal.iter().any(|effect| matches!(
            effect,
            OwnerEffect::Authorize { .. }
                | OwnerEffect::Store(
                    SessionStoreRequest::MarkDispatch(_)
                        | SessionStoreRequest::MarkQueuedDispatch(_)
                )
        )));
        if marking {
            assert!(after_removal.contains(&OwnerEffect::Store(
                SessionStoreRequest::UndoDispatch(queued.clone())
            )));
            after_removal.extend(apply(
                &mut state,
                OwnerEvent::Store(SessionStoreResult::UndoDispatch {
                    input: queued.clone(),
                    outcome: EffectOutcome::Applied,
                }),
            ));
        }
        assert!(
            after_removal.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
                input: queued,
                reason: RevokeReason::SkillSelectionChanged,
            }))
        );
    }
}

#[test]
fn last_live_turn_distinguishes_a_stop_even_when_the_agent_finishes_normally() {
    let finish = |stop: bool| {
        let mut state = fresh();
        let run = restore_live(&mut state, 10);
        let prompt = input(run.generation, 11);
        let primary = send_prompt(&mut state, &prompt);
        if stop {
            let cancel = authorization(&command(
                &mut state,
                SessionOwnerCommand::CancelTurn {
                    generation: run.generation,
                    turn: prompt.turn,
                },
            ));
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
            assert_eq!(
                state.snapshot().turn,
                SessionTurn::Cancelling { turn: prompt.turn }
            );
        }
        end_turn(&mut state, primary);
        state.snapshot().last_live_turn.expect("terminal evidence")
    };
    let ordinary = finish(false);
    let stopped = finish(true);
    assert_eq!(ordinary.outcome, stopped.outcome);
    assert_ne!(
        ordinary, stopped,
        "the snapshot must retain the stop request"
    );
}

#[test]
fn connection_loss_leaves_settled_turn_evidence_and_finishes_only_the_running_turn() {
    let mut settled = fresh();
    let settled_run = restore_live(&mut settled, 10);
    let first = input(settled_run.generation, 11);
    let authorization = send_prompt(&mut settled, &first);
    end_turn(&mut settled, authorization);
    let ended = settled.snapshot().last_live_turn.expect("known terminal");

    let mut running = fresh();
    let running_run = restore_live(&mut running, 20);
    let second = input(running_run.generation, 21);
    send_prompt(&mut running, &second);

    let settled_effects = apply(&mut settled, OwnerEvent::ConnectionLost);
    let running_effects = apply(&mut running, OwnerEvent::ConnectionLost);

    assert_eq!(settled.snapshot().last_live_turn, Some(ended));
    assert!(!settled_effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Reply(SessionOwnerReply::InputFinished { .. })
    )));
    assert!(
        running_effects.contains(&OwnerEffect::Reply(SessionOwnerReply::InputFinished {
            input: second,
            remote: RemoteEffect::Unknown,
        }))
    );
    assert_late(&running, OwnerEvent::ConnectionLost);
    assert_late(&settled, OwnerEvent::ConnectionLost);
}
