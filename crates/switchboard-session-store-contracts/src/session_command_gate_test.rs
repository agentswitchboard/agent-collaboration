use super::{SavedSessionCommand::*, SessionCommandRefusal, SessionDesiredState};
#[test]
fn only_history_fork_replay_and_repeat_archive_survive_archival() {
    let states = [
        SessionDesiredState::Open,
        SessionDesiredState::Closed { closed_at_ms: 42 },
        SessionDesiredState::Archived,
    ];
    let allow = Ok(());
    let closed = Err(SessionCommandRefusal::Closed);
    let archived = Err(SessionCommandRefusal::Archived);
    let live = [allow, closed, archived];
    let reversible = [allow, allow, archived];
    let always = [allow; 3];
    for (command, expected) in [
        (Message, live),
        (Wake, live),
        (Schedule, live),
        (Prompt, live),
        (Load, live),
        (Resume, live),
        (Steer, live),
        (Queue, live),
        (Rename, live),
        (Interrupt, live),
        (Compact, live),
        (Close, reversible),
        (Reopen, reversible),
        (Archive, always),
        (Read, always),
        (Replay, always),
        (Fork, always),
    ] {
        assert_eq!(
            states.map(|state| state.authorize(command)),
            expected,
            "{command:?}"
        );
    }
}
