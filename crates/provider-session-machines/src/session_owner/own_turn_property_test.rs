//! A turn the program runs by itself is only shown. Two owners live through the same
//! history, one of them with own turns; what they ask of the program and of the store is the
//! same, step by step.
use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use session_event_model::{StopReason, TurnLostReason};

struct TwoOwners {
    plain: SessionOwnerState,
    observing: SessionOwnerState,
    run: SessionGeneration,
    /// What the program and the store answer next, in the order they were asked.
    answers: std::collections::VecDeque<OwnerEvent>,
    shown_turn: Option<TurnId>,
    own_turn: Option<TurnId>,
    ends: Vec<(TurnId, TurnOutcome)>,
}

fn is_shown(effect: &OwnerEffect) -> bool {
    matches!(effect, OwnerEffect::Publish(_))
}

fn answers_to(effect: &OwnerEffect) -> Vec<OwnerEvent> {
    match effect {
        OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, .. }) => {
            vec![OwnerEvent::Store(SessionStoreResult::Terminal {
                write: *write,
                outcome: EffectOutcome::Applied,
            })]
        }
        OwnerEffect::Store(SessionStoreRequest::MarkDispatch(TurnDispatchMark {
            input, ..
        }))
        | OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(input)) => {
            vec![mark_prompt(input)]
        }
        OwnerEffect::Store(SessionStoreRequest::MarkSteerDispatch(input)) => {
            vec![OwnerEvent::Store(SessionStoreResult::SteerDispatch {
                input: input.clone(),
                outcome: EffectOutcome::Applied,
            })]
        }
        OwnerEffect::Authorize {
            authorization,
            work: AuthorizedWork::Prompt(_),
        } => vec![
            OwnerEvent::Dispatch(DispatchResult::Taken(authorization.clone())),
            OwnerEvent::Dispatch(DispatchResult::PromptFinished {
                authorization: authorization.clone(),
                outcome: WireOutcome::Confirmed(PromptCompletion {
                    turn_usage: None,
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                    response: String::new(),
                }),
            }),
        ],
        OwnerEffect::Authorize {
            authorization,
            work: AuthorizedWork::Steer { .. },
        } => vec![
            OwnerEvent::Dispatch(DispatchResult::Taken(authorization.clone())),
            OwnerEvent::Dispatch(DispatchResult::SteerFinished {
                authorization: authorization.clone(),
                outcome: WireOutcome::Confirmed(()),
            }),
        ],
        _ => Vec::new(),
    }
}

impl TwoOwners {
    fn start() -> Self {
        let mut plain = fresh();
        let run = restore_live(&mut plain, 1).generation;
        Self {
            observing: plain.clone(),
            plain,
            run,
            answers: std::collections::VecDeque::new(),
            shown_turn: None,
            own_turn: None,
            ends: Vec::new(),
        }
    }

    /// Every start has one end, and no two turns are open at once.
    fn show(&mut self, effects: &[OwnerEffect]) {
        for effect in effects {
            let OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) = effect else {
                continue;
            };
            for fact in facts {
                match fact {
                    PublicationFact::Live(SessionPublication::TurnStarted { turn, .. }) => {
                        assert_eq!(self.shown_turn.replace(*turn), None, "two turns at once");
                    }
                    PublicationFact::Live(SessionPublication::TurnEnded {
                        turn, outcome, ..
                    }) => {
                        assert_eq!(
                            self.shown_turn.take(),
                            Some(*turn),
                            "an end without a start"
                        );
                        self.ends.push((*turn, outcome.clone()));
                    }
                    _ => {}
                }
            }
        }
        let shown = self.observing.snapshot().projection.state;
        let running = matches!(shown, session_event_model::SessionState::Running);
        if self.shown_turn.is_some() {
            assert!(running, "an open turn reads as running: {shown:?}");
        }
    }

    /// The same event for both: the same answer, and the same work asked for.
    fn both(&mut self, event: OwnerEvent) -> bool {
        let plain = decide(&self.plain, event.clone());
        let observing = decide(&self.observing, event.clone());
        let (plain, observing) = match (plain, observing) {
            (Ok(plain), Ok(observing)) => (plain, observing),
            (Err(plain), Err(observing)) => {
                assert_eq!(format!("{plain:?}"), format!("{observing:?}"), "{event:?}");
                return false;
            }
            (plain, observing) => panic!("{event:?}: {plain:?} but {observing:?}"),
        };
        let asked = |effects: &[OwnerEffect]| -> Vec<OwnerEffect> {
            effects
                .iter()
                .filter(|&effect| !is_shown(effect))
                .cloned()
                .collect()
        };
        let work = asked(&observing.effects.effects);
        assert_eq!(asked(&plain.effects.effects), work, "{event:?}");
        self.answers.extend(work.iter().flat_map(answers_to));
        self.plain = plain.next;
        self.observing = observing.next;
        self.show(&observing.effects.effects);
        true
    }

    /// Only the second owner hears what the program does by itself, and asks for nothing.
    fn observe(&mut self, event: OwnerEvent) -> bool {
        let Ok(commit) = decide(&self.observing, event) else {
            return false;
        };
        assert!(commit.effects.effects.iter().all(is_shown));
        self.observing = commit.next;
        self.show(&commit.effects.effects);
        true
    }

    fn own_turn_starts(&mut self, turn: TurnId) -> bool {
        let started = self.observe(OwnerEvent::OwnTurnObserved {
            run: self.run,
            turn,
        });
        if started {
            self.own_turn = Some(turn);
        }
        started
    }

    fn own_turn_ends(&mut self, turn: TurnId) -> bool {
        self.observe(OwnerEvent::ObservedTurnEnded {
            run: self.run,
            turn,
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        })
    }
}

#[test]
fn own_turns_change_nothing_but_what_is_shown() {
    let mut reach = ReachTracker::new(&[
        "an own turn started",
        "an own turn ended by its mark",
        "a mark came a second time",
        "one own turn directly after another",
        "a prompt ended an own turn",
        "a prompt was refused or late in both",
        "an own turn was lost with its run",
        "no own turn beside a prompt's turn",
    ]);
    hegel::Hegel::new(|case| one_history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    reach.assert_all_reached();
}

fn one_history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let mut owners = TwoOwners::start();
    let mut last_step_ended_own = false;
    for step in 0..case.draw(gs::integers::<u64>().min_value(4).max_value(24)) {
        let request = input(owners.run, 100 + step);
        let mut ended_own = false;
        match case.draw(gs::integers::<u8>().max_value(9)) {
            0..=2 => {
                let beside = matches!(
                    owners.observing.snapshot().turn,
                    SessionTurn::Running { .. }
                );
                if owners.own_turn_starts(request.turn) {
                    assert!(!beside, "an own turn beside a prompt's");
                    reach.mark("an own turn started");
                    if last_step_ended_own {
                        reach.mark("one own turn directly after another");
                    }
                } else if beside {
                    reach.mark("no own turn beside a prompt's turn");
                }
            }
            3 | 4 => {
                if let Some(turn) = owners.own_turn {
                    let was_open = owners.shown_turn == Some(turn);
                    assert_eq!(owners.own_turn_ends(turn), was_open);
                    ended_own = was_open;
                    reach.mark(if was_open {
                        "an own turn ended by its mark"
                    } else {
                        "a mark came a second time"
                    });
                }
            }
            5 | 6 => {
                let admission = match case.draw(gs::integers::<u8>().max_value(3)) {
                    0 => PromptAdmission::Auto {
                        steering_supported: true,
                    },
                    1 => PromptAdmission::DeliveryAuto {
                        steering_supported: true,
                    },
                    2 => PromptAdmission::Queue,
                    _ => PromptAdmission::Direct,
                };
                let accepted = owners.both(OwnerEvent::Command(SessionOwnerCommand::Prompt {
                    input: request,
                    admission,
                }));
                if !accepted {
                    reach.mark("a prompt was refused or late in both");
                }
            }
            7 => {
                // A steer that names the turn on the screen, whoever started it.
                let turn = owners.shown_turn.unwrap_or(request.turn);
                owners.both(OwnerEvent::Command(SessionOwnerCommand::Steer {
                    input: OwnerInput { turn, ..request },
                    supported: true,
                    origin: SteerOrigin::Named,
                }));
            }
            _ => {
                if let Some(answer) = owners.answers.pop_front() {
                    let before = owners.ends.len();
                    owners.both(answer);
                    let gave_way = owners.ends[before..].iter().any(|(turn, outcome)| {
                        Some(*turn) == owners.own_turn
                            && *outcome
                                == TurnOutcome::Ended {
                                    stop_reason: StopReason::Unknown(
                                        StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned(),
                                    ),
                                    local_cause: None,
                                }
                    });
                    if gave_way {
                        reach.mark("a prompt ended an own turn");
                    }
                }
            }
        }
        last_step_ended_own = ended_own;
    }
    let own_was_open = owners.own_turn.is_some() && owners.shown_turn == owners.own_turn;
    let own_turn = owners.own_turn;
    owners.both(OwnerEvent::RunLost(owners.run));
    assert_eq!(owners.shown_turn, None, "a turn outlived its run");
    if own_was_open {
        assert_eq!(
            owners.ends.last(),
            own_turn
                .map(|turn| {
                    (
                        turn,
                        TurnOutcome::Lost {
                            reason: TurnLostReason::ProviderRetired,
                        },
                    )
                })
                .as_ref()
        );
        reach.mark("an own turn was lost with its run");
    }
    assert!(
        !owners.own_turn_starts(TurnId(uuid(99_999))),
        "an own turn on a run that is gone"
    );
}

#[test]
fn a_close_ends_an_open_own_turn_before_the_session_reads_as_unloaded() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1).generation;
    let own = TurnId(uuid(7));
    apply(&mut state, OwnerEvent::OwnTurnObserved { run, turn: own });
    let close = start_close(&mut state, run, 8);

    let closed = deadline(&mut state, OwnerDeadline::Close(close));

    let shown: Vec<_> = closed
        .iter()
        .filter_map(|effect| match effect {
            OwnerEffect::Publish(PublicationBatch::Commit { facts, .. }) => Some(facts),
            _ => None,
        })
        .flatten()
        .filter_map(|fact| match fact {
            PublicationFact::Live(SessionPublication::TurnEnded { turn, .. }) => {
                Some(format!("{turn:?} ended"))
            }
            PublicationFact::Live(SessionPublication::Unloaded(_)) => Some("unloaded".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [format!("{own:?} ended"), "unloaded".to_owned()]);
    assert_eq!(state.snapshot().own_turn, Some(ObservedOwnTurn::Ended(own)));
}
