use super::*;
use hegel::generators as gs;
use state_machine_core::check_state_machine_transitions;

const LOG_REASON: SaveRefusal = SaveRefusal::Log(SessionLogEventRefusal::TurnNotOpen);
const FIRST: SaveAttempt = SaveAttempt(1);
const SECOND: SaveAttempt = SaveAttempt(2);

fn responses(attempt: SaveAttempt) -> [SaveEvent; 4] {
    [
        SaveEvent::Begin(attempt),
        SaveEvent::Confirmed(attempt),
        SaveEvent::FileTrouble(attempt, RecordingBehindReason::Full),
        SaveEvent::Refused(attempt, LOG_REASON),
    ]
}

#[test]
fn declared_edges_cover_every_state_event_pair() {
    let states = [
        SaveState::default(),
        SaveState::Waiting {
            next: SECOND,
            trouble: Some(RecordingBehindReason::Busy),
        },
        SaveState::Writing(SECOND),
        SaveState::Saved,
        SaveState::Ended(SaveEnd::Shown),
        SaveState::Ended(SaveEnd::SavedNotShown),
        SaveState::Ended(SaveEnd::Refused(LOG_REASON)),
        SaveState::Ended(SaveEnd::GivenUp(GiveUpReason::SecondStop)),
    ];
    let events = [FIRST, SECOND, SaveAttempt(3)]
        .into_iter()
        .flat_map(responses)
        .chain([
            SaveEvent::Refused(SECOND, SaveRefusal::Unplaceable),
            SaveEvent::Refused(SECOND, SaveRefusal::SupersededBeforeIntake),
            SaveEvent::GiveUp(GiveUpReason::SecondStop),
            SaveEvent::GiveUp(GiveUpReason::WriterEnded),
            SaveEvent::GiveUp(GiveUpReason::SaveDriverCrashed),
            SaveEvent::GiveUp(GiveUpReason::SaveDriverCrashedOutcomeUnknown),
            SaveEvent::Shown,
            SaveEvent::NotShown,
        ]);
    check_state_machine_transitions::<SaveMachine>(
        states
            .into_iter()
            .flat_map(|state| events.clone().map(move |event| (state, event))),
    )
    .unwrap();
}

#[test]
fn retry_fences_the_first_attempt_even_while_waiting() {
    let (writing, _) =
        SaveMachine::transition(&SaveState::default(), SaveEvent::Begin(FIRST)).unwrap();
    let (waiting, _) = SaveMachine::transition(
        &writing,
        SaveEvent::FileTrouble(FIRST, RecordingBehindReason::Full),
    )
    .unwrap();
    assert_eq!(
        waiting,
        SaveState::Waiting {
            next: SECOND,
            trouble: Some(RecordingBehindReason::Full)
        }
    );
    let (retrying, _) = SaveMachine::transition(&waiting, SaveEvent::Begin(SECOND)).unwrap();
    for state in [waiting, retrying] {
        for stale in responses(FIRST) {
            assert_eq!(
                SaveMachine::transition(&state, stale),
                Err(TransitionError::Stale)
            );
        }
        for future in responses(SaveAttempt(3)) {
            assert!(matches!(
                SaveMachine::transition(&state, future),
                Err(TransitionError::NotAllowed { .. })
            ));
        }
    }
    assert_eq!(
        SaveMachine::transition(&retrying, SaveEvent::Confirmed(SECOND))
            .unwrap()
            .0,
        SaveState::Saved
    );
}

fn draw_event(case: &hegel::TestCase, next: SaveAttempt) -> SaveEvent {
    let attempt = match case.draw(gs::integers::<u8>().max_value(3)) {
        0 => FIRST,
        1 => SaveAttempt(next.0 + 1),
        _ => next,
    };
    match case.draw(gs::integers::<u8>().max_value(9)) {
        0 | 1 => SaveEvent::Begin(attempt),
        2 | 3 => SaveEvent::Confirmed(attempt),
        4 | 5 => {
            let reason = match case.draw(gs::integers::<u8>().max_value(6)) {
                0 => RecordingBehindReason::Recovering,
                1 => RecordingBehindReason::Overdue,
                2 => RecordingBehindReason::Busy,
                3 => RecordingBehindReason::Stalled,
                4 => RecordingBehindReason::Full,
                5 => RecordingBehindReason::Damaged,
                _ => RecordingBehindReason::Unavailable,
            };
            SaveEvent::FileTrouble(attempt, reason)
        }
        6 => SaveEvent::Refused(
            attempt,
            match case.draw(gs::integers::<u8>().max_value(2)) {
                0 => LOG_REASON,
                1 => SaveRefusal::Unplaceable,
                _ => SaveRefusal::SupersededBeforeIntake,
            },
        ),
        7 => SaveEvent::GiveUp(match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => GiveUpReason::SecondStop,
            1 => GiveUpReason::WriterEnded,
            2 => GiveUpReason::SaveDriverCrashed,
            _ => GiveUpReason::SaveDriverCrashedOutcomeUnknown,
        }),
        8 => SaveEvent::Shown,
        _ => SaveEvent::NotShown,
    }
}

#[test]
fn generated_attempts_never_undo_confirmation_or_change_an_ending() {
    let mut coverage = [0_usize; 5];
    hegel::Hegel::new(|case| {
        let mut state = SaveState::default();
        let mut next = FIRST;
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(40)) {
            let event = draw_event(&case, next);
            let transition = SaveMachine::transition(&state, event);
            if state.is_terminal() {
                assert!(transition.is_err(), "ended {state:?} accepted {event:?}");
                continue;
            }
            // Expected effects are derived from the history of accepted attempts.
            let valid = match event {
                SaveEvent::Begin(attempt)
                    if attempt == next && matches!(state, SaveState::Waiting { .. }) =>
                {
                    Some(SaveState::Writing(attempt))
                }
                SaveEvent::Confirmed(attempt) if state == SaveState::Writing(attempt) => {
                    Some(SaveState::Saved)
                }
                SaveEvent::FileTrouble(attempt, reason) if state == SaveState::Writing(attempt) => {
                    next = SaveAttempt(next.0 + 1);
                    coverage[0] += 1;
                    Some(SaveState::Waiting {
                        next,
                        trouble: Some(reason),
                    })
                }
                SaveEvent::Refused(attempt, reason)
                    if attempt == next && state != SaveState::Saved =>
                {
                    Some(SaveState::Ended(SaveEnd::Refused(reason)))
                }
                SaveEvent::GiveUp(reason) if state != SaveState::Saved => {
                    Some(SaveState::Ended(SaveEnd::GivenUp(reason)))
                }
                SaveEvent::Shown if state == SaveState::Saved => {
                    Some(SaveState::Ended(SaveEnd::Shown))
                }
                SaveEvent::NotShown if state == SaveState::Saved => {
                    Some(SaveState::Ended(SaveEnd::SavedNotShown))
                }
                SaveEvent::Begin(_)
                | SaveEvent::Confirmed(_)
                | SaveEvent::FileTrouble(_, _)
                | SaveEvent::Refused(_, _)
                | SaveEvent::GiveUp(_)
                | SaveEvent::Shown
                | SaveEvent::NotShown => None,
            };
            if let Some(expected) = valid {
                assert_eq!(
                    transition,
                    Ok((expected, Vec::new())),
                    "{state:?}, {event:?}"
                );
                state = expected;
                match state {
                    SaveState::Ended(SaveEnd::Shown) => coverage[1] += 1,
                    SaveState::Ended(SaveEnd::SavedNotShown) => coverage[2] += 1,
                    SaveState::Ended(SaveEnd::Refused(_)) => coverage[3] += 1,
                    SaveState::Ended(SaveEnd::GivenUp(_)) => coverage[4] += 1,
                    SaveState::Waiting { .. } | SaveState::Writing(_) | SaveState::Saved => {}
                }
            } else {
                assert!(
                    transition.is_err(),
                    "unexpected {state:?}, {event:?}: {transition:?}"
                );
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(2_000))
    .run();
    eprintln!("retry, shown, not shown, refused, given up: {coverage:?}");
    assert!(coverage.into_iter().all(|count| count > 0));
}
