//! Sample a command for the current history, keeping real refusals in the draw.
use super::{Operation, State, Step};
use hegel::generators as gs;

pub(super) fn next(case: &hegel::TestCase, state: State, running: bool, waiting: bool) -> Step {
    use Step::{
        Archive, Close, Compact, Fork, Lost, OtherDoor, Prompt, Queue, Reconnect, Reopen, Restart,
        Resume, SendNow, Stop,
    };
    let mut choices = vec![
        Prompt,
        Queue,
        Compact,
        Fork,
        Resume,
        Reconnect,
        Restart,
        Lost(Operation::Fork, false),
        Lost(Operation::Fork, true),
    ];
    if state == State::Archived {
        choices.extend([Reopen, Close, Archive]);
    } else {
        // Either confirmed archive ends the open/closed part of this history.
        // Give each one slot, and repeat the nonterminal choices.
        choices.extend_from_within(..);
        choices.extend([Archive, Lost(Operation::Archive, true)]);
        choices.extend([Lost(Operation::Archive, false); 2]);
        if state == State::Closed {
            for _ in 0..4 {
                choices.extend([
                    Reopen,
                    Lost(Operation::Reopen, false),
                    Lost(Operation::Reopen, true),
                ]);
            }
            choices.push(Close);
        } else {
            choices.extend([OtherDoor, OtherDoor, OtherDoor, Reopen]);
            for _ in 0..3 {
                choices.extend([
                    Close,
                    Lost(Operation::Close, false),
                    Lost(Operation::Close, true),
                ]);
            }
            if running {
                choices.extend([Stop; 7]);
                choices.extend([Queue; 14]);
            } else {
                choices.extend([Lost(Operation::Compact, false); 3]);
                for _ in 0..4 {
                    choices.extend([
                        Prompt,
                        Lost(Operation::Compact, true),
                        Lost(Operation::Compact, false),
                    ]);
                }
            }
        }
    }
    if waiting {
        choices.extend([SendNow; 18]);
    }
    if state == State::Open {
        use crate::queue_hold_steps::{Edit, HoldStep};
        choices.extend([Step::Hold(HoldStep::draw(case)); 12]);
        if waiting {
            // Give removal of a held entry the same weight as a named release.
            choices.extend([Step::Edit(Edit::Pull); 9]);
            choices.extend([Step::Edit(Edit::Delete); 9]);
            choices.extend([Step::Edit(Edit::Send); 3]);
        }
    }
    case.draw(gs::sampled_from(choices))
}
