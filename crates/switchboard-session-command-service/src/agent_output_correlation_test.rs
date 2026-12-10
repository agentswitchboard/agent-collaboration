//! R62: a placed prompt is seen at the agent only on agent output that answers it.

use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::TurnId;

use super::{AgentOutputCorrelation, AnsweringOutput};

fn session() -> SessionLogKey {
    SessionLogKey::new("service/endpoint/session".to_owned())
}

fn turn(value: &str) -> TurnId {
    value.parse().expect("turn id")
}

const TURN_A: &str = "0190f5d6-0000-7000-8000-00000000000a";
const TURN_B: &str = "0190f5d6-0000-7000-8000-00000000000b";

/// A prompt that started its turn is seen at the turn's first output, whichever of placement
/// and output comes first, and only once.
#[test]
fn a_started_prompt_is_seen_at_its_turns_first_output_in_either_order() {
    // Arrange
    let correlation = AgentOutputCorrelation::default();
    let (session, first, second) = (session(), turn(TURN_A), turn(TURN_B));

    // Act: placed then output on turn A; output then placed on turn B.
    let placed_first = correlation.placed(&session, "x", &first, AnsweringOutput::AnyOnTurn);
    let answered_first = correlation.agent_output(&session, &first, 3);
    let repeated = correlation.agent_output(&session, &first, 4);
    let early_output = correlation.agent_output(&session, &second, 9);
    let placed_late = correlation.placed(&session, "y", &second, AnsweringOutput::AnyOnTurn);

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
    let steered_now =
        correlation.placed(&session, "steer", &running, AnsweringOutput::AfterPlace(5));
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
