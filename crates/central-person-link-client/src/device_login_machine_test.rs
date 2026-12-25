use super::{
    ClockInstant, DeviceLoginEffect as Effect, DeviceLoginEnd as End, DeviceLoginEvent as Event,
    DeviceLoginMachine as Machine, DeviceLoginState as State, DevicePollOutcome as Poll,
    DevicePollWindow, Duration, EventTag, FleetCredentialError, StateMachine, StateTag,
    TRANSITIONS, TokenExchangeError, Transition, TransitionError,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use state_machine_core::{check_declared_transitions, check_state_machine_transitions};

fn at(seconds: u64) -> ClockInstant {
    ClockInstant::ZERO.after(Duration::from_secs(seconds))
}

fn start(arrival: u64, interval: u64, lifetime: u64) -> Event {
    Event::Started {
        dispatched: at(0),
        arrived: at(arrival),
        interval: Duration::from_secs(interval),
        expires_in: Duration::from_secs(lifetime),
    }
}

fn reply(seconds: u64, outcome: Poll) -> Event {
    Event::PollSettled {
        now: at(seconds),
        outcome,
    }
}

fn events() -> [Event; 10] {
    [
        start(1, 5, 60),
        start(60, 5, 60),
        Event::Woke(at(5)),
        Event::Woke(at(6)),
        Event::Woke(at(60)),
        reply(7, Poll::Pending),
        reply(7, Poll::Approved),
        reply(7, Poll::Denied),
        Event::SaveSettled(Ok(())),
        Event::SaveSettled(Err(FleetCredentialError::Changed)),
    ]
}

#[test]
fn every_state_event_pair_obeys_the_table_in_both_directions() {
    let window = DevicePollWindow {
        interval: Duration::from_secs(5),
        next_poll: at(6),
        deadline: at(60),
    };
    let states = [
        State::Starting,
        State::Waiting(window),
        State::Polling(window),
        State::Saving,
        State::LoggedIn,
        State::Ended(End::Denied),
    ];
    let cases = states
        .into_iter()
        .flat_map(|state| events().map(|event| (state, event)));
    check_state_machine_transitions::<Machine>(cases.clone()).unwrap();
    check_declared_transitions(cases, TRANSITIONS, |state, event| {
        let result = Machine::transition(state, event);
        let expected = match state {
            State::Starting => "started",
            State::Waiting(_) => "woke",
            State::Polling(_) => "pollSettled",
            State::Saving => "saveSettled",
            State::LoggedIn | State::Ended(_) => {
                assert_eq!(result, Err(TransitionError::Stale));
                return None;
            }
        };
        if event.event_tag() != expected {
            assert_eq!(
                result,
                Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag()
                })
            );
            None
        } else {
            Some(result.unwrap().0)
        }
    })
    .unwrap();
}

fn checked(state: State, event: Event, expected: State, effects: &[Effect]) -> State {
    let (next, emitted) = Machine::transition(&state, event).unwrap();
    assert_eq!(next, expected);
    assert_eq!(emitted, effects);
    assert!(TRANSITIONS.contains(&Transition {
        from: state.state_tag(),
        event: event.event_tag(),
        to: next.state_tag(),
        terminal: next.is_terminal(),
    }));
    if next.is_terminal() {
        for later in events() {
            assert_eq!(
                Machine::transition(&next, later),
                Err(TransitionError::Stale)
            );
        }
    }
    next
}

#[test]
fn zero_retry_after_cannot_undo_slow_down_or_extend_the_deadline() {
    let mut window = DevicePollWindow {
        interval: Duration::from_secs(5),
        next_poll: at(6),
        deadline: at(20),
    };
    let polling = State::Polling(window);
    window.interval = Duration::from_secs(10);
    window.next_poll = at(18);
    checked(
        polling,
        reply(8, Poll::SlowDown),
        State::Waiting(window),
        &[],
    );
    let polling = State::Polling(window);
    window.next_poll = at(29);
    let waiting = checked(
        polling,
        reply(
            19,
            Poll::Unavailable {
                retry_after: Some(Duration::ZERO),
            },
        ),
        State::Waiting(window),
        &[],
    );
    assert_eq!(window.wake_at(), at(20));
    checked(
        waiting,
        Event::Woke(at(20)),
        State::Ended(End::Expired),
        &[],
    );
    checked(
        polling,
        reply(20, Poll::Pending),
        State::Ended(End::Expired),
        &[],
    );
    checked(
        polling,
        reply(22, Poll::Approved),
        State::Saving,
        &[Effect::SaveCredential],
    );
    checked(
        polling,
        reply(23, Poll::Approved),
        State::Ended(End::Expired),
        &[],
    );
}

#[test]
fn generated_device_histories_respect_cadence_deadline_and_terminal_results() {
    let mut reach = ReachTracker::new(&[
        "logged_in",
        "denied",
        "refused",
        "expired_start",
        "expired_wake",
        "expired_server",
        "expired_grace_missed",
        "grace_saved",
        "slow_down",
        "unavailable_floored",
        "unavailable_honored",
        "early_wake",
        "token_error",
        "save_failed",
        "pending",
    ]);
    // Keep reach across the entire campaign. Each history has its own integer-seconds oracle.
    hegel::Hegel::new(|case| {
        let lifetime = case.draw(gs::integers::<u64>().min_value(1).max_value(1800));
        let deadline = lifetime.min(900);
        let arrival = case.draw(gs::integers::<u64>().max_value(30));
        let mut cadence = case.draw(gs::integers::<u64>().min_value(1).max_value(60));
        let event = start(arrival, cadence, lifetime);
        let expired = State::Ended(End::Expired);
        if arrival >= deadline {
            checked(State::Starting, event, expired, &[]);
            reach.mark("expired_start");
            return;
        }
        let mut due = arrival + cadence;
        let mut window = DevicePollWindow {
            interval: Duration::from_secs(cadence),
            next_poll: at(due),
            deadline: at(deadline),
        };
        let mut state = checked(
            State::Starting,
            event,
            State::Waiting(window),
            &[Effect::ShowInstructions],
        );
        let polls = case.draw(gs::integers::<u8>().max_value(12));
        for index in 0..=polls {
            let early = due.min(deadline) - 1;
            checked(state, Event::Woke(at(early)), state, &[]);
            reach.mark("early_wake");
            let wake = due.min(deadline);
            assert_eq!(window.wake_at(), at(wake));
            if wake >= deadline {
                checked(state, Event::Woke(at(wake)), expired, &[]);
                reach.mark("expired_wake");
                return;
            }
            state = checked(
                state,
                Event::Woke(at(wake)),
                State::Polling(window),
                &[Effect::PollToken],
            );
            assert!(matches!(
                Machine::transition(&state, Event::Woke(at(wake))),
                Err(TransitionError::NotAllowed { .. })
            ));
            let now = wake + case.draw(gs::integers::<u64>().max_value(15));
            if index == polls {
                let ending = case.draw(gs::integers::<u8>().max_value(6));
                let (time, outcome, result, label) = match ending {
                    0 => (now, Poll::Denied, End::Denied, "denied"),
                    1 => (
                        now,
                        Poll::Refused("invalid_client"),
                        End::Refused("invalid_client"),
                        "refused",
                    ),
                    2 => (now, Poll::Expired, End::Expired, "expired_server"),
                    3 => (
                        deadline + 3,
                        Poll::Approved,
                        End::Expired,
                        "expired_grace_missed",
                    ),
                    4 => (
                        now,
                        Poll::TokenError(TokenExchangeError::Binding),
                        End::TokenError(TokenExchangeError::Binding),
                        "token_error",
                    ),
                    _ => {
                        let at_grace = ending == 5;
                        let time = if at_grace { deadline + 2 } else { wake };
                        let saving = checked(
                            state,
                            reply(time, Poll::Approved),
                            State::Saving,
                            &[Effect::SaveCredential],
                        );
                        if case.draw(gs::booleans()) {
                            checked(saving, Event::SaveSettled(Ok(())), State::LoggedIn, &[]);
                            reach.mark(if at_grace { "grace_saved" } else { "logged_in" });
                        } else {
                            let changed = FleetCredentialError::Changed;
                            checked(
                                saving,
                                Event::SaveSettled(Err(changed)),
                                State::Ended(End::SaveFailed(changed)),
                                &[],
                            );
                            reach.mark("save_failed");
                        }
                        return;
                    }
                };
                checked(state, reply(time, outcome), State::Ended(result), &[]);
                reach.mark(label);
                return;
            }
            let (outcome, delay, label) = match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => (Poll::Pending, cadence, "pending"),
                1 => {
                    cadence += 5;
                    (Poll::SlowDown, cadence, "slow_down")
                }
                _ => {
                    let after = case.draw(gs::integers::<u64>().max_value(120));
                    let (delay, label) = if after < cadence {
                        (cadence, "unavailable_floored")
                    } else {
                        (after, "unavailable_honored")
                    };
                    (
                        Poll::Unavailable {
                            retry_after: Some(Duration::from_secs(after)),
                        },
                        delay,
                        label,
                    )
                }
            };
            if now >= deadline {
                checked(state, reply(now, outcome), expired, &[]);
                return;
            }
            due = now + delay;
            window.next_poll = at(due);
            window.interval = Duration::from_secs(cadence);
            state = checked(state, reply(now, outcome), State::Waiting(window), &[]);
            reach.mark(label);
        }
    })
    .settings(hegel::Settings::new().test_cases(2048).seed(Some(145)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
