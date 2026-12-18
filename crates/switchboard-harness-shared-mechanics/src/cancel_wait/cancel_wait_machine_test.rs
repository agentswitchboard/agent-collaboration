use super::*;
use state_machine_core::check_state_machine_transitions;

#[test]
fn cancel_wait_declares_exactly_the_four_custody_transitions() {
    use CancelWaitEvent::{Begin, Discard, Take};
    use CancelWaitState::{Absent, Pending};
    let cases = [
        (Absent, Begin, Ok(Pending)),
        (Pending, Begin, Ok(Pending)),
        (Pending, Take, Ok(Absent)),
        (Pending, Discard, Ok(Absent)),
        (Absent, Take, Err(CancelWaitRefusal::NotPending)),
        (Absent, Discard, Err(CancelWaitRefusal::NotPending)),
    ];
    assert_eq!(
        check_state_machine_transitions::<CancelWaitMachine>(
            cases.map(|(state, event, _)| (state, event))
        ),
        Ok(())
    );
    for (state, event, expected) in cases {
        assert_eq!(
            CancelWaitMachine::transition(&state, event),
            expected
                .map(|next| (next, vec![]))
                .map_err(TransitionError::Domain)
        );
        assert!(!state.is_terminal());
    }
    assert_eq!(CancelWaitRefusal::NotPending.refusal_tag(), "not_pending");
}
