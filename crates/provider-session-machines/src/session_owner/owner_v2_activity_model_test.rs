use super::v2_test_support::*;
use super::*;
use crate::ProviderSessionActivity;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use session_event_model::{
    Identity, PendingInteraction, PendingInteractions, QuestionField, QuestionFields,
    QuestionRequest, SessionEvent, SessionState, StopReason,
};

// Replay the controller's actual state-bearing facts using the Hub event
// semantics. The contract expectations below come from the input history.
struct ActivityReader {
    owner: SessionOwnerState,
    running: bool,
    pending: BTreeMap<String, PendingInteraction>,
    offline: Option<SessionState>,
}

impl ActivityReader {
    fn open(attempt: u64) -> (Self, SessionGeneration) {
        let mut owner = new_owner();
        let (run, _) = restore_on_wire(&mut owner, attempt, RestoredMode::Observed);
        let effects = prepare_live(&mut owner, run);
        let mut reader = Self {
            owner,
            running: false,
            pending: BTreeMap::new(),
            offline: Some(SessionState::Unloaded),
        };
        reader.replay(&effects);
        reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
        (reader, run.generation)
    }

    fn step(&mut self, event: OwnerEvent) -> Vec<OwnerEffect> {
        let effects = deliver(&mut self.owner, event);
        self.replay(&effects);
        effects
    }

    fn replay(&mut self, effects: &[OwnerEffect]) {
        for fact in published_facts(effects) {
            match fact {
                PublicationFact::Live(SessionPublication::Activated { .. }) => self.offline = None,
                PublicationFact::Live(
                    SessionPublication::Closed(_) | SessionPublication::Unloaded(_),
                ) => {
                    self.offline = Some(SessionState::Unloaded);
                    self.running = false;
                }
                PublicationFact::Live(SessionPublication::ActivityObserved { running, .. }) => {
                    assert!(
                        self.pending.is_empty(),
                        "activity overwrote a pending interaction"
                    );
                    self.running = *running;
                }
                PublicationFact::Live(SessionPublication::TurnStarted { .. }) => {
                    self.running = true
                }
                PublicationFact::Live(SessionPublication::TurnEnded { .. }) => {
                    assert!(self.pending.is_empty());
                    self.running = false;
                }
                PublicationFact::Stream {
                    event: SessionEvent::InteractionRequested { interaction },
                    ..
                } => {
                    assert!(
                        self.pending
                            .insert(interaction.request_id().to_owned(), interaction.clone())
                            .is_none()
                    );
                }
                PublicationFact::Stream {
                    event: SessionEvent::InteractionResolved { request_id },
                    ..
                } => {
                    assert!(self.pending.remove(request_id).is_some());
                }
                _ => {}
            }
        }
    }

    fn assert_views(&self, unattributed_running: bool, turn: SessionTurn, state: SessionState) {
        let replayed = if let Some(offline) = &self.offline {
            offline.clone()
        } else if let Some(pending) =
            PendingInteractions::new(self.pending.values().cloned().collect())
        {
            SessionState::RequiresAction { pending }
        } else if self.running {
            SessionState::Running
        } else {
            SessionState::Idle
        };
        let snapshot = self.owner.snapshot();
        assert_eq!(snapshot.projection.state, state);
        assert_eq!(replayed, state);
        assert_eq!(snapshot.unattributed_running, unattributed_running);
        assert_eq!(snapshot.turn, turn);
        let expected_activity = match (&state, unattributed_running || turn != SessionTurn::Idle) {
            (SessionState::Unloaded, _) => ProviderSessionActivity::NotLoaded,
            (_, true) => ProviderSessionActivity::Running,
            (_, false) => ProviderSessionActivity::Idle,
        };
        assert_eq!(snapshot.activity(), expected_activity);
    }
}

fn published_facts(effects: &[OwnerEffect]) -> impl Iterator<Item = &PublicationFact> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) => Some(facts),
            _ => None,
        })
        .flatten()
}

fn activity_observation(run: SessionGeneration, running: bool) -> OwnerEvent {
    OwnerEvent::ObservedActivity {
        run,
        activity: if running {
            ObservedRunActivity::Running
        } else {
            ObservedRunActivity::Idle
        },
    }
}

fn activity_changes(effects: &[OwnerEffect]) -> Vec<(SessionGeneration, bool)> {
    published_facts(effects)
        .filter_map(|fact| match fact {
            PublicationFact::Live(SessionPublication::ActivityObserved {
                generation,
                running,
            }) => Some((*generation, *running)),
            _ => None,
        })
        .collect()
}

#[test]
fn idle_commits_even_when_the_queued_prompt_claim_is_refused() {
    let (mut reader, run) = ActivityReader::open(1);
    reader.step(activity_observation(run, true));
    let input = owner_input(run, 2);
    reader.step(OwnerEvent::Command(prompt_command(
        &input,
        PromptAdmission::Queue,
    )));

    // Inject a stale queue sequence so the real cell refuses Claim with NotHead.
    let (sequence, pending) = reader.owner.prompts.pop_first().expect("queued prompt");
    reader.owner.prompts.insert(sequence + 1, pending);
    let before = reader.owner.clone();
    let effects = reader.step(activity_observation(run, false));
    assert_eq!(activity_changes(&effects), [(run, false)]);
    reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
    assert_eq!(reader.owner.cell, before.cell);
    assert_eq!(reader.owner.prompts, before.prompts);
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        OwnerEffect::Store(_) | OwnerEffect::Authorize { .. }
    )));
}

#[test]
fn v2_observed_activity_gating_and_stale_run_fencing() {
    let mut reach = ReachTracker::new(&[
        "activity_running_queues_prompt",
        "activity_idle_wakes_queued_prompt",
        "activity_interaction_resolved_syncs_running",
        "activity_interaction_resolved_syncs_idle",
        "activity_cleared_on_close",
        "pending_questions_resolved_before_close",
        "activity_cleared_on_retire",
    ]);
    hegel::Hegel::new(|case| activity_history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("V2 observed activity reach: {reach:?}");
    reach.assert_all_reached();
}

fn activity_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let serial = u64::from(case.draw(gs::integers::<u32>())) + 20;
    let (mut reader, run) = ActivityReader::open(serial);
    if case.draw(gs::booleans()) {
        interaction_history(case, &mut reader, run, serial, reach);
        prompt_activity_history(case, &mut reader, run, serial, reach);
    } else {
        prompt_activity_history(case, &mut reader, run, serial, reach);
        interaction_history(case, &mut reader, run, serial, reach);
    }
    reader.step(activity_observation(run, true));
    reader.assert_views(true, SessionTurn::Idle, SessionState::Running);
    let close_requested = case.draw(gs::booleans());
    if close_requested {
        let pending_count = case.draw(gs::integers::<u8>().max_value(4));
        for index in 0..pending_count {
            reader.step(stream(
                run,
                SessionEvent::InteractionRequested {
                    interaction: question(serial + 10, index),
                },
            ));
        }
        assert_eq!(reader.pending.len(), usize::from(pending_count));
        let close = RunAttempt {
            generation: run,
            attempt: CloseAttempt(fixture_id(serial + 10)),
        };
        let effects = reader.step(OwnerEvent::Command(SessionOwnerCommand::Close {
            generation: run,
            attempt: close.attempt,
        }));
        assert!(reader.pending.is_empty());
        assert!(effects.contains(&OwnerEffect::Wire(SessionWireRequest::Close(close))));
        if pending_count > 0 {
            reach.mark("pending_questions_resolved_before_close");
        }
        reader.step(OwnerEvent::Wire(SessionWireResult::Close {
            run: close,
            outcome: WireOutcome::Confirmed(()),
        }));
    } else {
        reader.step(OwnerEvent::RunLost(run));
    }
    reader.assert_views(false, SessionTurn::Idle, SessionState::Unloaded);
    reach.mark(if close_requested {
        "activity_cleared_on_close"
    } else {
        "activity_cleared_on_retire"
    });

    let (replacement, _) = restore_on_wire(&mut reader.owner, serial + 11, RestoredMode::Observed);
    let activated = prepare_live(&mut reader.owner, replacement);
    reader.replay(&activated);
    assert_ne!(run, replacement.generation);
    assert_late(
        &reader.owner,
        activity_observation(run, case.draw(gs::booleans())),
    );
    reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
}

fn prompt_activity_history(
    case: &hegel::TestCase,
    reader: &mut ActivityReader,
    run: SessionGeneration,
    serial: u64,
    reach: &mut ReachTracker,
) {
    let input = owner_input(run, serial + 2);
    let offered_first = case.draw(gs::booleans());
    let admission = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => PromptAdmission::Queue,
        1 => PromptAdmission::Auto {
            steering_supported: case.draw(gs::booleans()),
        },
        _ => PromptAdmission::DeliveryAuto {
            steering_supported: case.draw(gs::booleans()),
        },
    };
    let offered = offered_first.then(|| {
        reader.step(OwnerEvent::Command(prompt_command(
            &input,
            PromptAdmission::Direct,
        )));
        exact_offer(
            &reader.step(dispatch_mark(&input)),
            &AuthorizedWork::Prompt(input.clone()),
        )
    });
    let running = reader.step(activity_observation(run, true));
    assert_eq!(activity_changes(&running), [(run, true)]);
    reader.assert_views(true, SessionTurn::Idle, SessionState::Running);
    assert_late(
        &reader.owner,
        activity_observation(SessionGeneration::UNTRACKED, false),
    );
    assert!(activity_changes(&reader.step(activity_observation(run, true))).is_empty());
    assert_eq!(reader.owner.snapshot().foreground, None);
    let probe = owner_input(run, serial + 3);
    for command in [
        prompt_command(&probe, PromptAdmission::Direct),
        prompt_command(&probe, PromptAdmission::DirectWhenIdle),
        SessionOwnerCommand::WarmPrompt(probe.clone()),
    ] {
        assert_refusal(
            &reader.owner,
            command,
            SessionOwnerRefusal::EffectInProgress(EffectInProgress::TurnInProgress),
        );
    }
    assert_refusal(
        &reader.owner,
        SessionOwnerCommand::Set {
            input: probe.input,
            setting: OwnerSetting {
                change: RunAttempt {
                    generation: run,
                    attempt: SettingApplication(probe.operation),
                },
                kind: ProviderSettingKind::Mode,
            },
            value: SettingValueId("plan".into()),
            expected_model: None,
        },
        SessionOwnerRefusal::SettingEffectInProgress(SettingEffectInProgress::PromptInProgress),
    );
    if !offered_first {
        let effects = reader.step(OwnerEvent::Command(prompt_command(&input, admission)));
        assert!(!effects.iter().any(|effect| matches!(
            effect,
            OwnerEffect::Store(_) | OwnerEffect::Authorize { .. } | OwnerEffect::PromptTaken(_)
        )));
        assert!(
            reader
                .owner
                .snapshot()
                .queue
                .iter()
                .any(|entry| entry.input == input && !entry.started)
        );
        reach.mark("activity_running_queues_prompt");
    }
    let idle = reader.step(activity_observation(run, false));
    assert_eq!(activity_changes(&idle), [(run, false)]);
    reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
    let key = offered.unwrap_or_else(|| {
        assert!(idle.iter().any(|effect| match effect {
            OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(marked)) =>
                admission == PromptAdmission::Queue && marked == &input,
            OwnerEffect::Store(SessionStoreRequest::MarkDispatch(marked)) =>
                admission != PromptAdmission::Queue && marked.input == input,
            _ => false,
        }));
        let key = exact_offer(
            &reader.step(dispatch_mark(&input)),
            &AuthorizedWork::Prompt(input.clone()),
        );
        reach.mark("activity_idle_wakes_queued_prompt");
        key
    });
    let turn = SessionTurn::Running { turn: input.turn };
    reader.step(OwnerEvent::Dispatch(DispatchResult::Taken(key.clone())));
    reader.assert_views(false, turn, SessionState::Running);
    assert!(activity_changes(&reader.step(activity_observation(run, true))).is_empty());
    reader.assert_views(true, turn, SessionState::Running);
    let ended = reader.step(OwnerEvent::Dispatch(DispatchResult::PromptFinished {
        authorization: key,
        outcome: WireOutcome::Confirmed(prompt_end(StopReason::EndTurn)),
    }));
    let transitions: Vec<_> = published_facts(&ended)
        .filter(|fact| {
            matches!(
                fact,
                PublicationFact::Live(
                    SessionPublication::TurnEnded { .. }
                        | SessionPublication::ActivityObserved { .. }
                )
            )
        })
        .collect();
    assert!(matches!(transitions.as_slice(), [
        PublicationFact::Live(SessionPublication::TurnEnded { generation, turn, idle: true, .. }),
        PublicationFact::Live(SessionPublication::ActivityObserved { generation: republished, running: true }),
    ] if *generation == run && *republished == run && *turn == input.turn));
    reader.assert_views(true, SessionTurn::Idle, SessionState::Running);
    reader.step(activity_observation(run, false));
    reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
}

fn interaction_history(
    case: &hegel::TestCase,
    reader: &mut ActivityReader,
    run: SessionGeneration,
    serial: u64,
    reach: &mut ReachTracker,
) {
    let running_after = case.draw(gs::booleans());
    reader.step(activity_observation(run, !running_after));
    let count = case.draw(gs::integers::<u8>().min_value(1).max_value(4));
    let mut pending: Vec<_> = (0..count).map(|index| question(serial, index)).collect();
    for interaction in &pending {
        reader.step(stream(
            run,
            SessionEvent::InteractionRequested {
                interaction: interaction.clone(),
            },
        ));
    }
    let awaiting_action = SessionState::RequiresAction {
        pending: PendingInteractions::new(pending.clone()).unwrap(),
    };
    reader.assert_views(!running_after, SessionTurn::Idle, awaiting_action.clone());
    for running in [!running_after, running_after] {
        assert!(activity_changes(&reader.step(activity_observation(run, running))).is_empty());
    }
    reader.assert_views(running_after, SessionTurn::Idle, awaiting_action);
    while !pending.is_empty() {
        let index = usize::from(case.draw(gs::integers::<u8>())) % pending.len();
        let request_id = pending.remove(index).request_id().to_owned();
        let resolved = SessionEvent::InteractionResolved { request_id };
        let effects = reader.step(stream(run, resolved.clone()));
        let facts: Vec<_> = published_facts(&effects).collect();
        if let Some(expected) = PendingInteractions::new(pending.clone()) {
            assert_eq!(
                facts,
                [&PublicationFact::Stream {
                    run,
                    event: resolved
                }]
            );
            reader.assert_views(
                running_after,
                SessionTurn::Idle,
                SessionState::RequiresAction { pending: expected },
            );
        } else {
            assert_eq!(
                facts,
                [
                    &PublicationFact::Stream {
                        run,
                        event: resolved
                    },
                    &PublicationFact::Live(SessionPublication::ActivityObserved {
                        generation: run,
                        running: running_after
                    }),
                ]
            );
            let state = if running_after {
                SessionState::Running
            } else {
                SessionState::Idle
            };
            reader.assert_views(running_after, SessionTurn::Idle, state);
            reach.mark(if running_after {
                "activity_interaction_resolved_syncs_running"
            } else {
                "activity_interaction_resolved_syncs_idle"
            });
        }
    }
    reader.step(activity_observation(run, false));
    reader.assert_views(false, SessionTurn::Idle, SessionState::Idle);
}

fn question(serial: u64, index: u8) -> PendingInteraction {
    PendingInteraction::Question {
        approver: Identity::Human {
            human_id: "owner".to_owned().try_into().unwrap(),
        },
        request: Box::new(QuestionRequest {
            request_id: format!("question-{serial}-{index}"),
            prompt: "May the session continue?".into(),
            fields: QuestionFields::new(vec![QuestionField::Boolean {
                field_id: "continue".into(),
                label: "Continue".into(),
                description: None,
                required: true,
            }])
            .unwrap(),
        }),
    }
}

fn stream(run: SessionGeneration, event: SessionEvent) -> OwnerEvent {
    OwnerEvent::Stream {
        run,
        expected_turn: None,
        event,
    }
}

#[test]
fn close_from_requires_action_resolves_the_permission_and_question_before_teardown() {
    use session_event_model::{
        ApprovalChoice, ApprovalEffect, ApprovalRequest, ApprovalScope, OfferedOption,
        OfferedOptionId, OfferedOptions, OptionsOrigin,
    };

    let (mut reader, generation) = ActivityReader::open(1);
    let approval = PendingInteraction::Approval {
        approver: Identity::Human {
            human_id: "owner".to_owned().try_into().unwrap(),
        },
        request: Box::new(ApprovalRequest {
            request_id: "permission".into(),
            title: "Approve the action".into(),
            description: None,
            subject: None,
            options_origin: OptionsOrigin::AgentOffered,
            options: OfferedOptions::new(vec![OfferedOption {
                option_id: OfferedOptionId::new("allow").unwrap(),
                label: "Allow".into(),
                choice: ApprovalChoice::new(ApprovalEffect::Allow, ApprovalScope::Once),
            }])
            .unwrap(),
        }),
    };
    let pending = vec![approval, question(1, 0)];
    for interaction in pending.iter().cloned() {
        reader.step(stream(
            generation,
            SessionEvent::InteractionRequested { interaction },
        ));
    }
    reader.assert_views(
        false,
        SessionTurn::Idle,
        SessionState::RequiresAction {
            pending: PendingInteractions::new(pending).unwrap(),
        },
    );

    let run = RunAttempt {
        generation,
        attempt: CloseAttempt(fixture_id(2)),
    };
    let closing = reader.step(OwnerEvent::Command(SessionOwnerCommand::Close {
        generation,
        attempt: run.attempt,
    }));
    let resolved: Vec<_> = published_facts(&closing)
        .filter_map(|fact| match fact {
            PublicationFact::Stream {
                run,
                event: SessionEvent::InteractionResolved { request_id },
            } if *run == generation => Some(request_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(resolved, ["permission", "question-1-0"]);
    assert!(reader.pending.is_empty());
    assert!(closing.contains(&OwnerEffect::Wire(SessionWireRequest::Close(run))));

    let finished = reader.step(OwnerEvent::Wire(SessionWireResult::Close {
        run,
        outcome: WireOutcome::Confirmed(()),
    }));
    assert!(
        published_facts(&finished)
            .any(|fact| { fact == &PublicationFact::Live(SessionPublication::Closed(generation)) })
    );
    reader.assert_views(false, SessionTurn::Idle, SessionState::Unloaded);
}
