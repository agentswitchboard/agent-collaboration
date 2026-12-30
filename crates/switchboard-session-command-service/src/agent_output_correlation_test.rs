//! R62: a placed prompt is seen at the agent only on agent output that answers it.

use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{ItemId, TurnId};

use super::{AgentOutputCorrelation, AnsweringOutput, RecordedPlacement};

fn session() -> SessionLogKey {
    SessionLogKey::new("service/endpoint/session".to_owned())
}

fn turn(value: &str) -> TurnId {
    value.parse().expect("turn id")
}

fn item(value: &str) -> ItemId {
    value.parse().expect("item id")
}

const TURN_A: &str = "0190f5d6-0000-7000-8000-00000000000a";
const TURN_B: &str = "0190f5d6-0000-7000-8000-00000000000b";
const ITEM_X: &str = "0190f5d6-0000-7000-8000-0000000000f1";
const ITEM_Y: &str = "0190f5d6-0000-7000-8000-0000000000f2";
const ITEM_OTHER: &str = "0190f5d6-0000-7000-8000-0000000000f3";

/// A prompt that started its turn is seen at the turn's first output, whichever of placement
/// and output comes first, and only once.
#[test]
fn a_started_prompt_is_seen_at_its_turns_first_output_in_either_order() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, first, second) = (session(), turn(TURN_A), turn(TURN_B));

    // Act: placed then output on turn A; output then placed on turn B.
    let placed_first = correlation.placed(
        &session,
        "x",
        &first,
        &item(ITEM_X),
        AnsweringOutput::AnyOnTurn,
    );
    let answered_first = correlation.agent_output(&session, &first, 3);
    let repeated = correlation.agent_output(&session, &first, 4);
    let early_output = correlation.agent_output(&session, &second, 9);
    let placed_late = correlation.placed(
        &session,
        "y",
        &second,
        &item(ITEM_Y),
        AnsweringOutput::AnyOnTurn,
    );

    // Assert
    assert!(!placed_first, "no output on turn A yet");
    assert_eq!(answered_first, ["x"]);
    assert!(repeated.is_empty(), "x is answered once");
    assert!(early_output.is_empty(), "nothing placed on turn B yet");
    assert!(placed_late, "turn B's output came before y's placement");
}

/// Output on another turn never answers a prompt, and output placed before a steered prompt's
/// own message answered something earlier.
#[test]
fn output_on_another_turn_or_before_a_steer_answers_nothing() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, running, other) = (session(), turn(TURN_A), turn(TURN_B));
    let earlier_output = correlation.agent_output(&session, &running, 2);

    // Act
    let steered_now = correlation.placed(
        &session,
        "steer",
        &running,
        &item(ITEM_X),
        AnsweringOutput::AfterPlace(5),
    );
    let other_turn = correlation.agent_output(&session, &other, 7);
    let still_before = correlation.agent_output(&session, &running, 4);
    let after_steer = correlation.agent_output(&session, &running, 6);

    // Assert
    assert!(earlier_output.is_empty());
    assert!(!steered_now, "output at 2 came before the steer at 5");
    assert!(other_turn.is_empty());
    assert!(
        still_before.is_empty(),
        "an earlier item at 4 is not an answer"
    );
    assert_eq!(after_steer, ["steer"]);
}

/// A reset numbers the view afresh from 0. A steer awaited after its message at 5 of the old
/// numbering is anchored again: with its message gone from the new view, the first output the
/// new view places, at 0, answers it, though 0 is lower than the old 5. Output remembered under
/// the old numbering is let go, so it answers nothing placed after the reset.
#[test]
fn after_a_reset_a_steer_is_answered_by_output_in_the_new_numbering() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, running) = (session(), turn(TURN_A));
    let steered = correlation.placed(
        &session,
        "steer",
        &running,
        &item(ITEM_X),
        AnsweringOutput::AfterPlace(5),
    );
    let old_output = correlation.agent_output(&session, &running, 9);
    let late = correlation.placed(
        &session,
        "late-steer",
        &running,
        &item(ITEM_Y),
        AnsweringOutput::AfterPlace(12),
    );

    // Act: the view resets, attached again empty; the agent outputs at the new place 0.
    correlation.view_attached(&session, Vec::new(), &[]);
    let late_after_reset = correlation.placed(
        &session,
        "after-reset",
        &running,
        &item(ITEM_OTHER),
        AnsweringOutput::AfterPlace(0),
    );
    let first_new_output = correlation.agent_output(&session, &running, 0);

    // Assert
    assert!(!steered);
    assert_eq!(old_output, ["steer"], "the old numbering's own answer");
    assert!(!late, "old output at 9 is before the steer at 12");
    assert!(
        !late_after_reset,
        "output at 9 of the old numbering is not compared with the new place 0"
    );
    assert_eq!(
        first_new_output,
        ["late-steer"],
        "the new numbering's first output answers the steer anchored from 0"
    );
}

/// When the view attached anew still holds a steer's user message, the steer is anchored after
/// that message's new place: output before it answers nothing, output after it answers.
#[test]
fn a_steer_is_anchored_after_its_message_in_the_view_attached_anew() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, running) = (session(), turn(TURN_A));
    correlation.placed(
        &session,
        "steer",
        &running,
        &item(ITEM_X),
        AnsweringOutput::AfterPlace(40),
    );

    // Act: the new view holds the steer's message at 3, and a later item at 7.
    correlation.view_attached(
        &session,
        Vec::new(),
        &[(item(ITEM_X), 3), (item(ITEM_OTHER), 7)],
    );
    let before_message = correlation.agent_output(&session, &running, 2);
    let after_message = correlation.agent_output(&session, &running, 4);

    // Assert
    assert!(
        before_message.is_empty(),
        "output at 2 is before the steer's 3"
    );
    assert_eq!(
        after_message,
        ["steer"],
        "output at 4 is after the steer's 3, though before the view's last item"
    );
}

/// Prompts the log reads as placed are awaited again on attach, each once: a started prompt by
/// any output on its turn, a steer from the first place after the view; one already awaited in
/// this run is kept as placed.
#[test]
fn recorded_placements_are_awaited_again_once() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, running, other) = (session(), turn(TURN_A), turn(TURN_B));
    correlation.placed(
        &session,
        "in-memory",
        &other,
        &item(ITEM_OTHER),
        AnsweringOutput::AnyOnTurn,
    );
    let recorded = vec![
        RecordedPlacement {
            request_id: "started".to_owned(),
            turn: running.clone(),
            user_item: item(ITEM_X),
            steered: false,
        },
        RecordedPlacement {
            request_id: "steered".to_owned(),
            turn: running.clone(),
            user_item: item(ITEM_Y),
            steered: true,
        },
        RecordedPlacement {
            request_id: "in-memory".to_owned(),
            turn: other.clone(),
            user_item: item(ITEM_OTHER),
            steered: false,
        },
    ];

    // Act: the view holds an item at 6 that is neither prompt's message.
    correlation.view_attached(&session, recorded, &[(item(ITEM_OTHER), 6)]);
    let at_six = correlation.agent_output(&session, &running, 6);
    let at_seven = correlation.agent_output(&session, &running, 7);
    let other_turn = correlation.agent_output(&session, &other, 0);

    // Assert
    assert_eq!(
        at_six,
        ["started"],
        "a steer waits for the view's next place"
    );
    assert_eq!(at_seven, ["steered"]);
    assert_eq!(other_turn, ["in-memory"], "awaited once, not twice");
}

#[test]
fn answers_are_correlated_beyond_both_previous_windows() {
    let correlation = AgentOutputCorrelation::default();
    let key = session();
    for n in 0..300 {
        let id = turn(&format!("0190f5d6-0000-7000-8000-{n:012}"));
        assert!(!correlation.placed(
            &key,
            &n.to_string(),
            &id,
            &item(ITEM_X),
            AnsweringOutput::AnyOnTurn
        ));
    }
    for n in 0..300 {
        let id = turn(&format!("0190f5d6-0000-7000-8000-{n:012}"));
        assert_eq!(correlation.agent_output(&key, &id, 1), [n.to_string()]);
    }
    assert!(correlation.placed(
        &key,
        "late",
        &turn("0190f5d6-0000-7000-8000-000000000000"),
        &item(ITEM_Y),
        AnsweringOutput::AnyOnTurn
    ));
}
