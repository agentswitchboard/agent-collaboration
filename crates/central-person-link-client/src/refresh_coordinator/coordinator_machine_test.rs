use super::{
    RefreshCoordinatorEffect as Effect, RefreshCoordinatorEvent as Event,
    RefreshCoordinatorMachine as Machine, RefreshCoordinatorRefusal as Refusal,
    RefreshCoordinatorState as State, StateMachine, TransitionError,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use state_machine_core::check_state_machine_transitions;

/// The contract as separate facts about one coordinator, kept apart from the machine's states:
/// is admission open, which flight runs, has it written, and what became of its Keychain calls.
#[derive(Clone, Debug)]
struct Facts {
    admission_open: bool,
    flight: Option<u64>,
    flight_has_written: bool,
    running_call: Option<u64>,
    late_call: Option<u64>,
}

#[derive(Debug, Eq, PartialEq)]
enum Answer {
    Took(Vec<Effect>),
    AdmissionClosed,
    /// The event names a flight or call that is already over.
    Old,
    /// The flight may not do this now.
    Forbidden,
}

impl Facts {
    const fn new() -> Self {
        Self {
            admission_open: true,
            flight: None,
            flight_has_written: false,
            running_call: None,
            late_call: None,
        }
    }

    fn everything_ended(&self) -> bool {
        [self.flight, self.running_call, self.late_call] == [None; 3]
    }

    fn told_when_idle(&self, mut effects: Vec<Effect>) -> Answer {
        if !self.admission_open && self.everything_ended() {
            effects.push(Effect::NotifyIdle);
        }
        Answer::Took(effects)
    }

    fn start_call(&mut self, call: u64, writes: bool) -> Answer {
        let one_call_at_a_time = self.running_call.is_none() && self.late_call.is_none();
        if self.flight.is_none() || !one_call_at_a_time {
            return Answer::Forbidden;
        }
        self.running_call = Some(call);
        self.flight_has_written |= writes;
        Answer::Took(vec![])
    }

    fn step(&mut self, event: Event) -> Answer {
        match event {
            Event::AdmitOrJoinFlight { .. } if !self.admission_open => Answer::AdmissionClosed,
            Event::AdmitOrJoinFlight { flight_id } => {
                if let Some(active) = self.flight {
                    return Answer::Took(vec![Effect::JoinActiveFlight { flight_id: active }]);
                }
                self.flight = Some(flight_id);
                self.flight_has_written = false;
                Answer::Took(vec![Effect::SpawnDetachedFlight {
                    flight_id,
                    wait_late_op: self.late_call,
                }])
            }
            Event::EnterBlockingLoad { op_id } => self.start_call(op_id, false),
            Event::EnterSaving { save_op_id } => self.start_call(save_op_id, true),
            Event::BlockingOpFinished { op_id } if self.running_call == Some(op_id) => {
                self.running_call = None;
                self.told_when_idle(vec![])
            }
            Event::BlockingOpFinished { op_id } if self.late_call == Some(op_id) => {
                self.late_call = None;
                self.told_when_idle(vec![
                    Effect::LogLateSettlement { op_id },
                    Effect::WakeLateWaiters,
                ])
            }
            Event::BlockingOpTimedOut { op_id } if self.running_call == Some(op_id) => {
                self.late_call = self.running_call.take();
                Answer::Took(vec![])
            }
            Event::FlightSettled { flight_id } if self.flight == Some(flight_id) => {
                self.flight = None;
                self.late_call = self.late_call.or(self.running_call.take());
                self.told_when_idle(vec![])
            }
            Event::BlockingOpFinished { .. }
            | Event::BlockingOpTimedOut { .. }
            | Event::FlightSettled { .. } => Answer::Old,
            Event::BeginDrain => {
                self.admission_open = false;
                self.told_when_idle(vec![])
            }
        }
    }

    fn as_state(&self) -> State {
        match self.flight {
            active_flight if !self.admission_open => State::Draining {
                active_flight,
                blocking_op: self.running_call,
                late_blocking_op: self.late_call,
            },
            None => State::Idle {
                late_blocking_op: self.late_call,
            },
            Some(flight_id) if self.flight_has_written => State::Saving {
                flight_id,
                save_op_id: self.running_call,
                late_blocking_op: self.late_call,
            },
            Some(flight_id) => State::Refreshing {
                flight_id,
                blocking_op: self.running_call,
                late_blocking_op: self.late_call,
            },
        }
    }
}

/// Applies one event to both, requires the same answer and state, and returns the answer.
fn step_both(state: &mut State, facts: &mut Facts, event: Event) -> Answer {
    let before = state.clone();
    let expected = facts.step(event);
    let observed = match Machine::transition(state, event) {
        Ok((next, effects)) => {
            *state = next;
            Answer::Took(effects)
        }
        Err(TransitionError::Domain(Refusal::AdmissionClosed)) => Answer::AdmissionClosed,
        Err(TransitionError::Stale) => Answer::Old,
        Err(TransitionError::NotAllowed { .. }) => Answer::Forbidden,
    };
    assert_eq!(observed, expected, "{before:?} on {event:?}");
    assert_eq!(*state, facts.as_state(), "{before:?} on {event:?}");
    observed
}

const FLIGHT: u64 = 1;
const CALL: u64 = 2;
const UNKNOWN: u64 = 9;

/// Every shape a coordinator can have, with at most one Keychain call.
fn every_shape() -> Vec<Facts> {
    let mut shapes = Vec::new();
    for admission_open in [true, false] {
        for (running_call, late_call) in [(None, None), (Some(CALL), None), (None, Some(CALL))] {
            for (flight, flight_has_written) in
                [(None, false), (Some(FLIGHT), false), (Some(FLIGHT), true)]
            {
                if flight.is_none() && running_call.is_some() {
                    continue;
                }
                shapes.push(Facts {
                    admission_open,
                    flight,
                    flight_has_written,
                    running_call,
                    late_call,
                });
            }
        }
    }
    shapes
}

fn every_event() -> [Event; 10] {
    [
        Event::AdmitOrJoinFlight { flight_id: UNKNOWN },
        Event::EnterBlockingLoad { op_id: UNKNOWN },
        Event::EnterSaving {
            save_op_id: UNKNOWN,
        },
        Event::BlockingOpFinished { op_id: CALL },
        Event::BlockingOpFinished { op_id: UNKNOWN },
        Event::BlockingOpTimedOut { op_id: CALL },
        Event::BlockingOpTimedOut { op_id: UNKNOWN },
        Event::FlightSettled { flight_id: FLIGHT },
        Event::FlightSettled { flight_id: UNKNOWN },
        Event::BeginDrain,
    ]
}

#[test]
fn every_state_and_event_pair_matches_the_contract_and_the_declared_table() {
    let mut cases = Vec::new();
    for shape in every_shape() {
        for event in every_event() {
            let mut state = shape.as_state();
            cases.push((state.clone(), event));
            step_both(&mut state, &mut shape.clone(), event);
        }
    }
    assert_eq!(cases.len(), 160);
    check_state_machine_transitions::<Machine>(cases).unwrap();
}

/// Runs a written history and requires each step's literal effects.
fn run_history(steps: &[(Event, &[Effect])]) -> State {
    let mut state = State::Idle {
        late_blocking_op: None,
    };
    for (event, effects) in steps {
        let (next, observed) = Machine::transition(&state, *event).unwrap();
        assert_eq!(observed, *effects, "{state:?} on {event:?}");
        state = next;
    }
    state
}

const ADMIT: Event = Event::AdmitOrJoinFlight { flight_id: 1 };
const SAVE: Event = Event::EnterSaving { save_op_id: 2 };
const SAVE_TIMED_OUT: Event = Event::BlockingOpTimedOut { op_id: 2 };
const SAVE_FINISHED: Event = Event::BlockingOpFinished { op_id: 2 };
const SETTLED: Event = Event::FlightSettled { flight_id: 1 };
const SPAWN: Effect = Effect::SpawnDetachedFlight {
    flight_id: 1,
    wait_late_op: None,
};

#[test]
fn a_timed_out_save_outlives_its_flight_and_the_next_flight_waits_for_it() {
    let state = run_history(&[
        (ADMIT, &[SPAWN]),
        (SAVE, &[]),
        (SAVE_TIMED_OUT, &[]),
        (SETTLED, &[]),
        (
            Event::AdmitOrJoinFlight { flight_id: 3 },
            &[Effect::SpawnDetachedFlight {
                flight_id: 3,
                wait_late_op: Some(2),
            }],
        ),
        (
            SAVE_FINISHED,
            &[
                Effect::LogLateSettlement { op_id: 2 },
                Effect::WakeLateWaiters,
            ],
        ),
    ]);
    assert_eq!(
        state,
        State::Refreshing {
            flight_id: 3,
            blocking_op: None,
            late_blocking_op: None,
        }
    );
}

#[test]
fn a_drain_is_idle_only_after_both_the_flight_and_its_late_save_end() {
    let late_finish = [
        Effect::LogLateSettlement { op_id: 2 },
        Effect::WakeLateWaiters,
    ];
    let late_finish_then_idle = [late_finish[0], late_finish[1], Effect::NotifyIdle];
    let begin: [(Event, &[Effect]); 4] = [
        (ADMIT, &[SPAWN]),
        (SAVE, &[]),
        (Event::BeginDrain, &[]),
        (SAVE_TIMED_OUT, &[]),
    ];
    let endings: [[(Event, &[Effect]); 2]; 2] = [
        [(SETTLED, &[]), (SAVE_FINISHED, &late_finish_then_idle)],
        [
            (SAVE_FINISHED, &late_finish),
            (SETTLED, &[Effect::NotifyIdle]),
        ],
    ];
    for ending in endings {
        let state = run_history(&[begin.as_slice(), ending.as_slice()].concat());
        assert_eq!(
            state,
            State::Draining {
                active_flight: None,
                blocking_op: None,
                late_blocking_op: None,
            }
        );
    }
}

#[test]
fn a_save_that_finishes_before_its_timeout_is_recorded_is_never_late() {
    for drain_first in [false, true] {
        let mut steps: Vec<(Event, &[Effect])> = vec![(ADMIT, &[SPAWN]), (SAVE, &[])];
        if drain_first {
            steps.push((Event::BeginDrain, &[]));
        }
        steps.push((SAVE_FINISHED, &[]));
        let state = run_history(&steps);
        assert_eq!(
            Machine::transition(&state, SAVE_TIMED_OUT),
            Err(TransitionError::Stale)
        );
    }
}

#[test]
fn generated_histories_match_the_contract() {
    let mut reach = ReachTracker::new(&[
        "next flight told to wait for a late call",
        "late call ended while idle",
        "late call ended under its own flight",
        "late call ended under the next flight",
        "late call ended while draining",
        "flight ended with its call running",
        "timeout after the call finished",
        "second save of one flight",
        "load after a save of one flight",
        "second call refused while one is late",
        "joined the active flight",
        "admission refused by a drain",
        "drain idle because the flight ended last",
        "drain idle because a late call ended last",
    ]);
    hegel::Hegel::new(|case| {
        let mut state = State::Idle {
            late_blocking_op: None,
        };
        let mut facts = Facts::new();
        let mut finished_on_time = None;
        let mut flight_that_called = None;
        let steps = case.draw(gs::integers::<u8>().min_value(1).max_value(40));
        for fresh in 1..=u64::from(steps) {
            let known_call = facts.running_call.or(facts.late_call);
            let call = match case.draw(gs::integers::<u8>().max_value(9)) {
                0 => fresh,
                1 | 2 => finished_on_time.unwrap_or(fresh),
                _ => known_call.or(finished_on_time).unwrap_or(fresh),
            };
            let flight = match case.draw(gs::integers::<u8>().max_value(9)) {
                0 => fresh,
                _ => facts.flight.unwrap_or(fresh),
            };
            let event = match case.draw(gs::integers::<u8>().max_value(24)) {
                0..=4 => Event::AdmitOrJoinFlight { flight_id: fresh },
                5..=7 => Event::EnterBlockingLoad { op_id: fresh },
                8..=12 => Event::EnterSaving { save_op_id: fresh },
                13..=16 => Event::BlockingOpFinished { op_id: call },
                17..=20 => Event::BlockingOpTimedOut { op_id: call },
                21..=23 => Event::FlightSettled { flight_id: flight },
                _ => Event::BeginDrain,
            };
            let before = facts.clone();
            let answer = step_both(&mut state, &mut facts, event);
            // The machine never allows a second Keychain call beside an unfinished one.
            assert!(facts.running_call.is_none() || facts.late_call.is_none());

            let went_idle =
                matches!(&answer, Answer::Took(effects) if effects.contains(&Effect::NotifyIdle));
            let late_ended = before.late_call.is_some() && facts.late_call.is_none();
            if facts.running_call.is_some() && before.running_call.is_none() {
                flight_that_called = facts.flight;
            }
            match (event, &answer) {
                (Event::AdmitOrJoinFlight { .. }, Answer::AdmissionClosed) => {
                    reach.mark("admission refused by a drain");
                }
                (Event::AdmitOrJoinFlight { .. }, _) if before.flight.is_some() => {
                    reach.mark("joined the active flight");
                }
                (Event::AdmitOrJoinFlight { .. }, _) if before.late_call.is_some() => {
                    reach.mark("next flight told to wait for a late call");
                }
                (Event::EnterSaving { .. }, Answer::Took(_)) if before.flight_has_written => {
                    reach.mark("second save of one flight");
                }
                (Event::EnterBlockingLoad { .. }, Answer::Took(_)) if before.flight_has_written => {
                    reach.mark("load after a save of one flight");
                }
                (Event::EnterSaving { .. }, Answer::Forbidden)
                    if before.flight.is_some() && before.late_call.is_some() =>
                {
                    reach.mark("second call refused while one is late");
                }
                (Event::BlockingOpFinished { op_id }, _) if before.running_call == Some(op_id) => {
                    finished_on_time = Some(op_id);
                }
                (Event::BlockingOpFinished { .. }, _) if late_ended => {
                    if !before.admission_open {
                        reach.mark("late call ended while draining");
                    } else if before.flight.is_none() {
                        reach.mark("late call ended while idle");
                    } else if before.flight == flight_that_called {
                        reach.mark("late call ended under its own flight");
                    } else {
                        reach.mark("late call ended under the next flight");
                    }
                    if went_idle {
                        reach.mark("drain idle because a late call ended last");
                    }
                }
                (Event::BlockingOpTimedOut { op_id }, Answer::Old)
                    if finished_on_time == Some(op_id) =>
                {
                    reach.mark("timeout after the call finished");
                }
                (Event::FlightSettled { .. }, Answer::Took(_)) => {
                    if before.running_call.is_some() {
                        reach.mark("flight ended with its call running");
                    }
                    if went_idle {
                        reach.mark("drain idle because the flight ended last");
                    }
                }
                _ => {}
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(2048).seed(Some(783)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
