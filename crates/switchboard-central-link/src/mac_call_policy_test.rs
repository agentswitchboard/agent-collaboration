use state_machine_core::{StateMachine, TransitionError, check_state_machine_transitions};

use super::{MacCallEffect, MacCallEvent, MacCallPhase, MacCallPhaseRefusal, MacCallPolicy};

#[test]
fn mac_call_policy_matches_every_declared_transition() {
    let phases = [
        MacCallPhase::Unseen,
        MacCallPhase::Refused,
        MacCallPhase::HandedOver,
        MacCallPhase::Writing,
        MacCallPhase::Written,
        MacCallPhase::Ended,
    ];
    let events = [
        MacCallEvent::RefuseByLink,
        MacCallEvent::HandOver,
        MacCallEvent::BeginWrite,
        MacCallEvent::WriteUntouched,
        MacCallEvent::FlushCompleted,
        MacCallEvent::WriteNotFlushed,
        MacCallEvent::AnswerDropped,
        MacCallEvent::ConnectionEnded,
    ];
    let cases = phases
        .into_iter()
        .flat_map(|phase| events.into_iter().map(move |event| (phase, event)));
    check_state_machine_transitions::<MacCallPolicy>(cases).unwrap();
}

#[test]
fn dropped_answer_and_unflushed_write_require_closing_the_connection() {
    let (phase, effects) =
        MacCallPolicy::transition(&MacCallPhase::HandedOver, MacCallEvent::AnswerDropped).unwrap();
    assert_eq!(phase, MacCallPhase::Ended);
    assert_eq!(effects, vec![MacCallEffect::CloseConnection]);

    let (phase, effects) =
        MacCallPolicy::transition(&MacCallPhase::Writing, MacCallEvent::WriteNotFlushed).unwrap();
    assert_eq!(phase, MacCallPhase::Ended);
    assert_eq!(effects, vec![MacCallEffect::CloseConnection]);

    // A write given up before any byte keeps the connection: the answer waits again.
    assert_eq!(
        MacCallPolicy::transition(&MacCallPhase::Writing, MacCallEvent::WriteUntouched),
        Ok((MacCallPhase::HandedOver, vec![]))
    );
    assert_eq!(
        MacCallPolicy::transition(&MacCallPhase::Refused, MacCallEvent::BeginWrite),
        Err(TransitionError::Domain(MacCallPhaseRefusal::WrongPhase))
    );
    assert_eq!(
        MacCallPolicy::transition(&MacCallPhase::Ended, MacCallEvent::ConnectionEnded),
        Err(TransitionError::Stale)
    );
}
