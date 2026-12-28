use super::*;
use central_engine_model::check_transitions;
use central_engine_test_support::reach::ReachTracker;
use central_engine_test_support::timer::{ReplayIds, context, time};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use mail::{MessageOutcome, MessageRefusal, MessageStatus, ReceiptKind};

/// The still-waiting mark, the cutoff inside its last grid step, and the deadline mark.
const NOTICE_MARK: i64 = 15;
const CUTOFF: i64 = 58;
const DEADLINE_MARK: i64 = 60;

fn initial(tell_sender: bool, owes_notice: bool) -> DirectReducerState {
    let machine_id: MachineId = "01890f2e-7b4c-7cc0-98c4-000000000001".parse().unwrap();
    DirectReducerState {
        subject: DirectMessageSubject {
            id: "01890f2e-7b4c-7cc0-98c4-0000000000a1".parse().unwrap(),
            sender_session: tell_sender.then(|| SessionRef {
                machine_id: machine_id.clone(),
                session_id: "sender".to_owned().try_into().unwrap(),
            }),
            sender_request_id: "01890f2e-7b4c-7cc0-98c4-0000000000b1".parse().unwrap(),
            recipient: machine_id,
            cutoff: time(CUTOFF),
            still_waiting_mark: owes_notice.then(|| time(NOTICE_MARK)),
            deadline_mark: time(DEADLINE_MARK),
        },
        lifecycle: DirectLifecycle::Queued,
        still_waiting_notified_at: None,
        deadline_settled_at: None,
    }
}

fn outcomes(effects: &[DirectMessageEffect], state: &DirectReducerState) -> Vec<MessageOutcome> {
    effects
        .iter()
        .map(|DirectMessageEffect::TellSender(message)| {
            let mail::MessageBody::DeliveryOutcome {
                message_id,
                request_id,
                outcome,
            } = &message.body
            else {
                panic!("expected an outcome");
            };
            assert_eq!(message_id, &state.subject.id);
            assert_eq!(request_id, &state.subject.sender_request_id);
            assert_eq!(Some(&message.target), state.subject.sender_session.as_ref());
            *outcome
        })
        .collect()
}

fn receipt(choice: u8, observed_at: Timestamp) -> ReceiptKind {
    match choice {
        0 => ReceiptKind::Delivered {
            arrived_at: observed_at,
        },
        1 => ReceiptKind::Seen {
            completed_at: observed_at,
        },
        2 => ReceiptKind::Refused {
            reason: MessageRefusal::AmbiguousSession,
        },
        _ => ReceiptKind::Refused {
            reason: MessageRefusal::UnknownSession,
        },
    }
}

fn due(minute: i64) -> DirectMessageEvent {
    DirectMessageEvent::Due {
        occurrence: time(minute),
    }
}

/// Choices 0 to 3 are receipts; 4 and 5 are the two marks; 6 is no mark at all.
fn event(choice: u8, observed_at: Timestamp) -> DirectMessageEvent {
    match choice {
        0..=3 => DirectMessageEvent::Receipt(receipt(choice, observed_at)),
        4 => due(NOTICE_MARK),
        5 => due(DEADLINE_MARK),
        _ => due(21),
    }
}

/// Rule R10 as the sender sees it, from independent observations: what arrived,
/// what ended the message, and when each mark was handled.
#[derive(Default)]
struct Oracle {
    owes_notice: bool,
    saved_at: Option<Timestamp>,
    first_final: Option<(u8, Timestamp)>,
    notified: Option<Timestamp>,
    settled: Option<Timestamp>,
}

type Refusal = TransitionError<DirectMessageRefusal>;

impl Oracle {
    fn expected_message_status(&self, deadline_passed: bool) -> MessageStatus {
        match self.first_final {
            Some((1, completed_at)) => MessageStatus::Seen { completed_at },
            Some((2, _)) => MessageStatus::Refused {
                reason: MessageRefusal::AmbiguousSession,
            },
            Some(_) => MessageStatus::Refused {
                reason: MessageRefusal::UnknownSession,
            },
            None => match self.saved_at {
                Some(arrived_at) => MessageStatus::Delivered {
                    arrived_at,
                    deadline_passed,
                },
                None => MessageStatus::Sent { deadline_passed },
            },
        }
    }

    fn next_mark(&self) -> Option<i64> {
        if self.first_final.is_some() || self.settled.is_some() {
            None
        } else if self.owes_notice && self.notified.is_none() {
            Some(NOTICE_MARK)
        } else {
            Some(DEADLINE_MARK)
        }
    }

    /// Handle the mark that is due. Past the cutoff the message no longer waits,
    /// and past the deadline mark only the ending is told.
    fn handle_mark(&mut self, now: i64) -> Option<MessageOutcome> {
        if self.owes_notice && self.notified.is_none() {
            self.notified = Some(time(now));
        }
        if now < DEADLINE_MARK {
            return (now < CUTOFF).then_some(MessageOutcome::StillWaiting {
                arrived_at: self.saved_at,
                cutoff: time(CUTOFF),
            });
        }
        self.settled = Some(time(now));
        Some(
            self.saved_at
                .map_or(MessageOutcome::DeliveryNotConfirmed, |arrived_at| {
                    MessageOutcome::DeliveredSeenNotConfirmed { arrived_at }
                }),
        )
    }

    fn handle_receipt(
        &mut self,
        choice: u8,
        at: Timestamp,
    ) -> Result<Option<MessageOutcome>, Refusal> {
        let covered = TransitionError::Domain(DirectMessageRefusal::AlreadyRecorded);
        if choice == 0 {
            if self.first_final.is_some() || self.saved_at.is_some() {
                return Err(covered);
            }
            self.saved_at = Some(at);
            return Ok(None);
        }
        if let Some((first, first_at)) = self.first_final {
            let repeated = first == choice && (choice != 1 || first_at == at);
            return Err(if repeated {
                covered
            } else {
                TransitionError::Domain(DirectMessageRefusal::AlreadySettled)
            });
        }
        self.first_final = Some((choice, at));
        let ReceiptKind::Refused { reason } = receipt(choice, at) else {
            return Ok(None);
        };
        Ok(self
            .settled
            .is_none()
            .then_some(MessageOutcome::Refused { reason }))
    }

    fn assert_matches(&self, state: &DirectReducerState, initial: &DirectReducerState) {
        for deadline_passed in [false, true] {
            assert_eq!(
                state.lifecycle.project_message_status(deadline_passed),
                self.expected_message_status(deadline_passed)
            );
        }
        assert_eq!(state.subject, initial.subject);
        assert_eq!(state.still_waiting_notified_at, self.notified);
        assert_eq!(state.deadline_settled_at, self.settled);
        assert_eq!(state.is_terminal(), self.first_final.is_some());
        assert_eq!(DirectMessage::next_due(state), self.next_mark().map(time));
    }
}

#[test]
fn every_generated_receipt_and_mark_matches_the_independent_oracle() {
    let mut reach = ReachTracker::new(&[
        "still waiting undelivered",
        "still waiting delivered",
        "deadline undelivered",
        "deadline delivered",
        "deadline before the notice",
        "notice dropped after the cutoff",
        "no notice owed",
        "refusal told",
        "refusal after the deadline",
        "seen",
        "stale mark",
        "covered receipt",
        "contradictory final",
    ]);
    Hegel::new(|case| one_transition_at_a_time(&case, &mut reach))
        .settings(Settings::new().test_cases(400))
        .run();
    reach.assert_all_reached();
}

/// One event: its choice, the time it was observed, and the time it is handled.
type Step = (u8, i64, i64);

/// Histories random events rarely line up. Each runs in every case, before the
/// same random events, so no labelled behavior is left to chance.
const OPENINGS: [&[Step]; 7] = [
    &[],
    &[(4, 0, 20)],
    &[(0, 8, 10), (4, 0, 20)],
    &[(4, 0, 59)],
    &[(4, 0, 70)],
    &[(0, 8, 10), (5, 0, 70)],
    &[(5, 0, 70), (2, 8, 70)],
];

fn one_transition_at_a_time(case: &TestCase, reach: &mut ReachTracker) {
    let session_sender = case.draw(gs::booleans());
    let random_steps = case.draw(gs::integers::<u8>().min_value(1).max_value(40));
    let random: Vec<Step> = (0..random_steps)
        .map(|_| {
            (
                case.draw(gs::integers::<u8>().max_value(6)),
                case.draw(gs::integers::<i64>().min_value(0).max_value(70)),
                case.draw(gs::sampled_from(vec![10, 20, 59, 70])),
            )
        })
        .collect();
    for owes_notice in [true, false] {
        for opening in OPENINGS {
            let steps = opening.iter().chain(&random).copied();
            assert_history_matches_the_oracle(session_sender, owes_notice, steps, reach);
        }
    }
}

fn assert_history_matches_the_oracle(
    session_sender: bool,
    owes_notice: bool,
    steps: impl Iterator<Item = Step>,
    reach: &mut ReachTracker,
) {
    let initial = initial(session_sender, owes_notice);
    let mut state = initial.clone();
    let mut oracle = Oracle {
        owes_notice,
        ..Oracle::default()
    };
    for (choice, observed_at, now) in steps {
        let at = time(observed_at);
        let mark = match choice {
            4 => Some(NOTICE_MARK),
            5 => Some(DEADLINE_MARK),
            6 => Some(21),
            _ => None,
        };
        let expected = match mark {
            None => oracle.handle_receipt(choice, at),
            Some(mark) if oracle.next_mark() == Some(mark) && now >= mark => {
                if now >= DEADLINE_MARK && mark == NOTICE_MARK {
                    reach.mark("deadline before the notice");
                }
                let told = oracle.handle_mark(now);
                if told.is_none() {
                    reach.mark("notice dropped after the cutoff");
                }
                Ok(told)
            }
            Some(_) => Err(TransitionError::Stale),
        };
        let actual =
            DirectMessage::transition(&state, event(choice, at), &mut context(now, &mut ReplayIds));
        match (expected, actual) {
            (Ok(expected), Ok((next, effects))) => {
                let told: Vec<_> = expected.filter(|_| session_sender).into_iter().collect();
                assert_eq!(outcomes(&effects, &initial), told);
                mark_outcome(expected, choice, &oracle, reach);
                state = next;
            }
            (Err(expected), Err(actual)) => {
                assert_eq!(actual, expected);
                reach.mark(match expected {
                    TransitionError::Stale => "stale mark",
                    TransitionError::Domain(DirectMessageRefusal::AlreadyRecorded) => {
                        "covered receipt"
                    }
                    _ => "contradictory final",
                });
            }
            pair => panic!("oracle and reducer differ: {pair:?}"),
        }
        oracle.assert_matches(&state, &initial);
    }
}

fn mark_outcome(
    outcome: Option<MessageOutcome>,
    choice: u8,
    oracle: &Oracle,
    reach: &mut ReachTracker,
) {
    match outcome {
        Some(MessageOutcome::StillWaiting {
            arrived_at: None, ..
        }) => reach.mark("still waiting undelivered"),
        Some(MessageOutcome::StillWaiting { .. }) => reach.mark("still waiting delivered"),
        Some(MessageOutcome::DeliveryNotConfirmed) => reach.mark("deadline undelivered"),
        Some(MessageOutcome::DeliveredSeenNotConfirmed { .. }) => reach.mark("deadline delivered"),
        Some(MessageOutcome::Refused { .. }) => reach.mark("refusal told"),
        None if choice == 1 => reach.mark("seen"),
        None if (2..=3).contains(&choice) => reach.mark("refusal after the deadline"),
        None => {}
    }
    if oracle.settled.is_some() && !oracle.owes_notice {
        reach.mark("no notice owed");
    }
}

/// What the sender hears over a whole history, with alarms running late or
/// never and receipts arriving at any time.
#[test]
fn a_sender_hears_one_wait_before_the_deadline_and_one_ending_in_any_order() {
    let mut reach = ReachTracker::new(&[
        "wait then ending",
        "wait then refusal",
        "ending alone",
        "receipt settled the notice",
        "receipt settled the deadline",
        "final receipt replaced the notice",
        "covered receipt kept the settled mark",
        "nothing told",
    ]);
    Hegel::new(|case| one_sender_history(&case, &mut reach))
        .settings(Settings::new().test_cases(400))
        .run();
    reach.assert_all_reached();
}

fn one_sender_history(case: &TestCase, reach: &mut ReachTracker) {
    let initial = initial(true, true);
    let mut state = initial.clone();
    let mut oracle = Oracle {
        owes_notice: true,
        ..Oracle::default()
    };
    let mut told = Vec::new();
    let mut now = 0;
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)) {
        now += case.draw(gs::integers::<i64>().min_value(0).max_value(30));
        let at = time(now);
        // Final receipts are drawn less often, so most histories reach both marks.
        let choice = case.draw(gs::sampled_from(vec![0, 0, 0, 0, 1, 2, 3, 4, 4]));
        let mark_due = oracle.next_mark().is_some_and(|mark| now >= mark);
        let mut expected = Vec::new();
        let event = if choice == 4 {
            // The alarm runs only a mark that is due.
            let Some(mark) = oracle.next_mark().filter(|_| mark_due) else {
                continue;
            };
            expected.extend(oracle.handle_mark(now));
            due(mark)
        } else {
            let waited = mark_due.then(|| oracle.handle_mark(now)).flatten();
            let ended = oracle.handle_receipt(choice, at);
            let still_waits = oracle.first_final.is_none() || oracle.settled.is_some();
            expected.extend(waited.filter(|_| still_waits));
            if let Ok(outcome) = ended {
                expected.extend(outcome);
            }
            match waited {
                Some(MessageOutcome::StillWaiting { .. }) if still_waits => {
                    reach.mark("receipt settled the notice");
                }
                Some(MessageOutcome::StillWaiting { .. }) => {
                    reach.mark("final receipt replaced the notice");
                }
                Some(_) => reach.mark("receipt settled the deadline"),
                None => {}
            }
            if mark_due && ended.is_err() {
                reach.mark("covered receipt kept the settled mark");
            }
            if !mark_due && ended.is_err() {
                let actual = apply_message_event(
                    &state,
                    event(choice, at),
                    &mut context(now, &mut ReplayIds),
                );
                assert_eq!(actual.err(), ended.err());
                continue;
            }
            event(choice, at)
        };
        let (next, effects) =
            apply_message_event(&state, event, &mut context(now, &mut ReplayIds)).unwrap();
        assert_eq!(outcomes(&effects, &initial), expected);
        assert!(
            effects.len() <= 1,
            "one commit publishes at most one sender notice"
        );
        state = next;
        oracle.assert_matches(&state, &initial);
        told.extend(expected);
    }
    assert_sender_transcript(&told, reach);
}

/// The promise itself, read from the transcript alone.
fn assert_sender_transcript(told: &[MessageOutcome], reach: &mut ReachTracker) {
    let is_wait = |outcome: &MessageOutcome| matches!(outcome, MessageOutcome::StillWaiting { .. });
    match told {
        [] => reach.mark("nothing told"),
        [only] if is_wait(only) => {}
        [_] => reach.mark("ending alone"),
        [wait, MessageOutcome::Refused { .. }] if is_wait(wait) => reach.mark("wait then refusal"),
        [wait, ending] if is_wait(wait) && !is_wait(ending) => reach.mark("wait then ending"),
        _ => panic!("the sender heard an impossible history: {told:?}"),
    }
}

#[test]
fn declared_edges_cover_every_receipt_and_mark_state_pair() {
    let mut states = vec![initial(true, true), initial(true, false)];
    for kinds in [&[0][..], &[4], &[0, 4], &[1], &[2], &[3]] {
        let mut state = initial(true, true);
        for &kind in kinds {
            state = DirectMessage::transition(
                &state,
                event(kind, time(8)),
                &mut context(20, &mut ReplayIds),
            )
            .unwrap()
            .0;
        }
        states.push(state);
    }
    for now in [20, 70] {
        let cases = states
            .clone()
            .into_iter()
            .flat_map(|state| (0..=6).map(move |choice| (state.clone(), event(choice, time(8)))));
        assert_eq!(
            check_transitions::<DirectMessage>(cases, &mut context(now, &mut ReplayIds)),
            Ok(())
        );
    }
}

#[test]
fn the_notice_fires_once_and_the_message_stays_due_at_its_deadline() {
    let queued = initial(true, true);
    assert!(matches!(
        DirectMessage::transition(&queued, due(NOTICE_MARK), &mut context(14, &mut ReplayIds)),
        Err(TransitionError::Stale)
    ));

    let (waiting, effects) =
        DirectMessage::transition(&queued, due(NOTICE_MARK), &mut context(15, &mut ReplayIds))
            .unwrap();
    assert_eq!(
        outcomes(&effects, &queued),
        [MessageOutcome::StillWaiting {
            arrived_at: None,
            cutoff: time(CUTOFF)
        }]
    );
    assert_eq!(waiting.lifecycle, DirectLifecycle::Queued);
    assert_eq!(waiting.deadline_settled_at, None);
    assert_eq!(waiting.active_mark(), time(DEADLINE_MARK));
    assert!(matches!(
        DirectMessage::transition(&waiting, due(NOTICE_MARK), &mut context(20, &mut ReplayIds)),
        Err(TransitionError::Stale)
    ));

    let (settled, effects) = DirectMessage::transition(
        &waiting,
        due(DEADLINE_MARK),
        &mut context(60, &mut ReplayIds),
    )
    .unwrap();
    assert_eq!(
        outcomes(&effects, &queued),
        [MessageOutcome::DeliveryNotConfirmed]
    );
    assert_eq!(settled.still_waiting_notified_at, Some(time(15)));
    assert_eq!(settled.deadline_settled_at, Some(time(60)));

    let (refused, effects) = DirectMessage::transition(
        &settled,
        DirectMessageEvent::Receipt(receipt(3, time(70))),
        &mut context(70, &mut ReplayIds),
    )
    .unwrap();
    assert!(effects.is_empty(), "a late refusal is silent");
    assert_eq!(
        refused.lifecycle.project_message_status(true),
        MessageStatus::Refused {
            reason: MessageRefusal::UnknownSession
        }
    );
}
