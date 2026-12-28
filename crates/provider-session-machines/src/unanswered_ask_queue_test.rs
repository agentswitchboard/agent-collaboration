#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! T-0185's waiting rule against a small agent that refuses a message while one
//! of its asks is open, as agy does, and whose harness reports can overtake
//! each other. In every history an ask is told at most once and only after its
//! own answer, a replaced run is told nothing more, a refusal is not retried
//! before a turn ended or the asks came down to none, and nothing is lost while
//! the run lives.

use super::{
    AttemptEnding, MAX_LISTED_NOTES, MessagePlacement, NoteKept, RunView, UnansweredAskBatch,
    UnansweredAskNotes, WatcherStep,
};
use crate::session_turn_machine::TurnId;

#[path = "unanswered_ask_queue_history_test.rs"]
mod history_harness;

use history_harness::{Reached, history};

const SESSION: &str = "session";
const FIRST_RUN: u8 = 1;
const REPLACEMENT_RUN: u8 = 2;

type Notes = UnansweredAskNotes<&'static str, u8, u32>;

fn turn(number: u128) -> TurnId {
    TurnId(uuid::Uuid::from_u128(number))
}

fn running(number: u128) -> RunView {
    RunView {
        turn: Some(turn(number)),
        last_ended: None,
        takes_message: true,
    }
}

fn sent(step: WatcherStep<u32>) -> (UnansweredAskBatch<u32>, MessagePlacement) {
    let WatcherStep::Send { batch, placement } = step else {
        panic!("expected a message, got {step:?}");
    };
    (batch, placement)
}

#[test]
fn a_note_goes_into_the_running_turn_and_opens_a_turn_on_an_idle_run() {
    for (view, expected) in [
        (running(1), MessagePlacement::IntoTurn(turn(1))),
        (
            RunView {
                turn: None,
                last_ended: Some(turn(1)),
                takes_message: true,
            },
            MessagePlacement::NewTurn,
        ),
    ] {
        // Arrange
        let mut notes = Notes::default();
        assert_eq!(
            notes.ask_ended(&SESSION, FIRST_RUN, 7),
            NoteKept::StartWatcher
        );

        // Act
        let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, view));
        notes.settle(
            &SESSION,
            FIRST_RUN,
            batch.clone(),
            AttemptEnding::PerhapsTaken,
        );

        // Assert
        assert_eq!((batch.listed(), batch.more()), (&[7][..], 0));
        assert_eq!(placement, expected);
        assert_eq!(
            notes.next_step(&SESSION, FIRST_RUN, view),
            WatcherStep::Stop
        );
    }
}

#[test]
fn a_note_waits_while_another_ask_is_open_and_an_older_count_changes_nothing() {
    // Arrange: one ask ended while another is still open.
    let mut notes = Notes::default();
    notes.open_asks(&SESSION, FIRST_RUN, 2, 2);
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    notes.open_asks(&SESSION, FIRST_RUN, 1, 5);

    // Act and assert: a count taken earlier arrives late and is ignored.
    notes.open_asks(&SESSION, FIRST_RUN, 0, 3);
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Wait
    );
    notes.open_asks(&SESSION, FIRST_RUN, 0, 6);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), [1]);
}

#[test]
fn a_run_that_takes_no_message_now_keeps_the_note() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let cancelling = RunView {
        takes_message: false,
        ..running(1)
    };
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, cancelling),
        WatcherStep::Wait
    );
    let _sent = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
}

#[test]
fn a_refused_message_waits_for_the_turns_end_and_an_idle_one_for_the_next_end() {
    // Arrange: refused inside turn 1.
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Wait
    );

    // Act: turn 1 ends, and the idle attempt is refused too.
    let after = |ended| RunView {
        turn: None,
        last_ended: Some(turn(ended)),
        takes_message: true,
    };
    let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, after(1)));
    assert_eq!(placement, MessagePlacement::NewTurn);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);

    // Assert: neither the same idle run nor a started turn asks again, its end does.
    for view in [
        after(1),
        RunView {
            turn: Some(turn(2)),
            ..after(1)
        },
    ] {
        assert_eq!(
            notes.next_step(&SESSION, FIRST_RUN, view),
            WatcherStep::Wait
        );
    }
    let _sent = sent(notes.next_step(&SESSION, FIRST_RUN, after(2)));
}

#[test]
fn asks_cleared_while_a_refused_message_was_out_let_it_be_tried_again() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    // A new ask made the agent refuse, and ended before the refusal was recorded.
    notes.open_asks(&SESSION, FIRST_RUN, 1, 1);
    notes.open_asks(&SESSION, FIRST_RUN, 0, 2);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);

    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), [1]);
}

#[test]
fn one_message_lists_eight_asks_and_counts_the_rest_also_after_a_refusal() {
    let mut notes = Notes::default();
    for id in 0..10 {
        let _kept = notes.ask_ended(&SESSION, FIRST_RUN, id);
    }
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 10);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);
    notes.open_asks(&SESSION, FIRST_RUN, 0, 1);

    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), (0..8).collect::<Vec<_>>());
    assert_eq!(batch.more(), 3);
}

#[test]
fn a_replaced_run_is_told_nothing_and_a_late_note_for_it_is_stale() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    notes.open_asks(&SESSION, REPLACEMENT_RUN, 1, 1);

    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Stop
    );
    assert_eq!(notes.ask_ended(&SESSION, FIRST_RUN, 2), NoteKept::Stale);
    notes.discard(&SESSION, FIRST_RUN);
    assert_eq!(
        notes.ask_ended(&SESSION, REPLACEMENT_RUN, 3),
        NoteKept::StartWatcher
    );
    assert_eq!(
        notes.next_step(&SESSION, REPLACEMENT_RUN, running(1)),
        WatcherStep::Wait
    );
}

#[test]
fn an_idle_run_is_tried_again_when_the_cause_of_the_refusal_is_over() {
    let idle = RunView {
        turn: None,
        last_ended: Some(turn(1)),
        takes_message: true,
    };
    type Report = fn(&mut Notes);
    let released: Report = |notes| notes.hold_released(&SESSION, FIRST_RUN);
    let changed: Report = |notes| notes.run_changed(&SESSION, FIRST_RUN);
    for (ending, other, end_of_cause) in [
        (AttemptEnding::HeldByEarlierSend, changed, released),
        (AttemptEnding::RunBusy, released, changed),
    ] {
        for during_the_attempt in [false, true] {
            // Arrange
            let mut notes = Notes::default();
            let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
            let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, idle));

            // Act
            other(&mut notes);
            if during_the_attempt {
                end_of_cause(&mut notes);
                notes.settle(&SESSION, FIRST_RUN, batch, ending);
            } else {
                notes.settle(&SESSION, FIRST_RUN, batch, ending);
                other(&mut notes);
                let waits = notes.next_step(&SESSION, FIRST_RUN, idle);
                assert_eq!(waits, WatcherStep::Wait, "{ending:?}");
                end_of_cause(&mut notes);
            }

            // Assert
            let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, idle));
            assert_eq!(batch.listed(), [1]);
            assert_eq!(placement, MessagePlacement::NewTurn);
        }
    }
}

#[test]
fn generated_histories_tell_each_ask_once_and_lose_none() {
    let mut reached = Reached::default();
    hegel::Hegel::new(|case: hegel::TestCase| history(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(600))
        .run();

    assert!(reached.refused_by_an_unreported_ask > 0, "{reached:?}");
    assert!(reached.late_count > 0, "{reached:?}");
    assert!(reached.replaced_with_notes > 0, "{reached:?}");
    assert!(reached.ended_with_notes > 0, "{reached:?}");
    assert!(reached.held_back > 0, "{reached:?}");
    assert!(reached.held_when_tried > 0, "{reached:?}");
    assert!(reached.released_during_the_try > 0, "{reached:?}");
    assert!(reached.busy_when_idle > 0, "{reached:?}");
    assert!(reached.into_turn > 0, "{reached:?}");
    assert!(reached.new_turn > 0, "{reached:?}");
    assert!(reached.counted_past_the_list > 0, "{reached:?}");
}
