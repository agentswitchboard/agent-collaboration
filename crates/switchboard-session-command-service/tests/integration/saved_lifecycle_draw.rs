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

// The target is constant for a Hegel run, including every shrink. Draw
// surrounding operations that preserve the target's admission conditions.
use crate::queue_hold_steps::{Edit, HOLDS, Hold, HoldStep};
use crate::r67_r66_bodies_and_bytes::FaultKind;

#[derive(Debug, Clone, Copy)]
pub(super) enum Target {
    Fault(FaultKind),
    Held(Hold),
    LostReply(bool),
    Free,
}

pub(super) fn groups() -> impl Iterator<Item = (Target, u64)> {
    FaultKind::ALL
        .into_iter()
        .map(Target::Fault)
        .chain(HOLDS.map(Target::Held))
        .chain([false, true].map(Target::LostReply))
        .map(|target| (target, 5))
        .chain([(Target::Free, 9)])
}

pub(super) fn opening(case: &hegel::TestCase, target: Target) -> Vec<Step> {
    use Step::{
        Archive, Close, Compact, Edit as Change, Fault, Fork, Hold as PlaceHold, Lost, OtherDoor,
        Prompt, Queue, Reconnect, Reopen, Restart, Resume, SendNow, Stop,
    };
    let mut path = Vec::new();
    for _ in 0..case.draw(gs::integers::<u8>().max_value(3)) {
        path.push(case.draw(gs::sampled_from(vec![Reconnect, OtherDoor, Fork])));
    }
    match target {
        Target::Fault(kind) => {
            path.push(case.draw(gs::sampled_from(vec![Prompt, Queue, Compact])));
            path.push(Fault(kind.draw(case)));
            match kind {
                FaultKind::CloseWhileOwed => path.extend([SendNow, Stop, Resume]),
                FaultKind::StopWhileOwed => path.extend([Resume, Queue, Stop, Restart]),
                FaultKind::StopWhileBehind => path.extend([Reconnect, OtherDoor, SendNow]),
                FaultKind::KnownNeighbour => path.extend([Prompt, Close, Reopen]),
                FaultKind::UnknownNeighbour => path.extend([Stop, Compact]),
            }
        }
        Target::Held(kind) => {
            path.push(PlaceHold(HoldStep {
                kind,
                seed: case.draw(gs::integers::<u8>()),
            }));
            if case.draw(gs::booleans()) {
                path.push(Reconnect);
            }
            match kind {
                Hold::Uncertain => path.push(Change(Edit::Send)),
                Hold::Unsupported => path.push(Change(Edit::Delete)),
                Hold::Damaged => path.push(Change(Edit::Pull)),
                Hold::Withdrawn => path.push(Resume),
            }
        }
        Target::LostReply(applied) => {
            let fork = Lost(Operation::Fork, applied);
            path.push(Lost(Operation::Compact, applied));
            if applied {
                path.push(Stop);
            }
            path.push(Lost(Operation::Close, applied));
            if !applied {
                path.push(Close);
            }
            path.push(Lost(Operation::Reopen, applied));
            if !applied {
                path.push(Reopen);
            }
            path.push(Lost(Operation::Archive, applied));
            if !applied {
                path.push(Archive);
            }
            let at = case.draw(gs::integers::<usize>().max_value(path.len() - 1));
            path.insert(at, fork);
        }
        Target::Free => path.push(case.draw(gs::sampled_from(vec![
            Prompt,
            Compact,
            Queue,
            Lost(Operation::Compact, true),
            Close,
            Lost(Operation::Compact, false),
        ]))),
    }
    path
}
