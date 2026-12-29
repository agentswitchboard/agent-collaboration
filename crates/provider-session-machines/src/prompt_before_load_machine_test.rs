#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use PromptBeforeLoad as S;
use PromptBeforeLoadEvent as V;
use state_machine_core::check_state_machine_transitions;

const EVENTS: [V; 6] = [
    V::Admitted,
    V::Cancel,
    V::SessionClosed,
    V::HandOver,
    V::OwnerTook,
    V::Refused,
];

#[test]
fn every_state_event_pair_reaches_exactly_the_declared_edges() {
    let states = [
        S::Joined,
        S::Waiting,
        S::HandingOver,
        S::WithOwner,
        S::Ended(PromptNotHandedOver::Cancelled),
        S::Ended(PromptNotHandedOver::SessionClosed),
        S::Ended(PromptNotHandedOver::Refused),
    ];
    let cases = states
        .into_iter()
        .flat_map(|state| EVENTS.into_iter().map(move |event| (state, event)));

    let checked = check_state_machine_transitions::<PromptBeforeLoadMachine>(cases);

    assert_eq!(checked, Ok(()));
}

/// Over every sequence of six events: nobody has a prompt before it is on record; once a cancel was taken, the owner never gets the prompt,
/// and once the owner has it, no cancel is taken here.
#[test]
fn a_cancel_and_the_owner_never_both_have_the_prompt() {
    let mut both_ways = [false; 2];
    for number in 0..EVENTS.len().pow(6) {
        let (mut rest, mut state) = (number, S::Joined);
        let (mut admitted, mut cancel_taken, mut owner_took) = (false, false, false);
        for _ in 0..6 {
            let event = EVENTS[rest % EVENTS.len()];
            rest /= EVENTS.len();
            if let Ok((next, _)) = PromptBeforeLoadMachine::transition(&state, event) {
                admitted |= event == V::Admitted;
                cancel_taken |= event == V::Cancel;
                owner_took |= event == V::OwnerTook;
                state = next;
            }
        }
        assert!(!(cancel_taken && owner_took), "sequence {number}");
        assert!(
            admitted || !(cancel_taken || owner_took),
            "sequence {number}"
        );
        both_ways[0] |= cancel_taken;
        both_ways[1] |= owner_took;
    }
    assert_eq!(both_ways, [true, true], "both endings were reached");
}
