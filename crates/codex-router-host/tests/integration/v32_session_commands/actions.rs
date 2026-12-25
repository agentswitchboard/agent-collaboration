//! Session actions through the command owner's port and the real adapter (R68, R75, R76,
//! R77): an interrupt stops exactly the named running turn, a rename saves the Router's title,
//! and fork and rewind are refused because no agent this Router drives can do them.

use switchboard_session_calls::{CommandAction, CommandEnding, CommandRefusalCode};

use super::commands::{auto, local_owner, person, stale_turn, start, started};
use super::rig::FixtureAgent;

const RUNNING: &str = "the running turn";
const TITLE: &str = "Release notes for 0.2";

fn refused_with(ending: &CommandEnding, code: CommandRefusalCode) -> bool {
    matches!(ending, CommandEnding::Refused { reason, .. } if *reason == code)
}

/// Oracle: R68 — an interrupt naming a turn that is not the running one is refused and stops
/// nothing; an interrupt naming the running turn is answered `StopRequested` for it, and the
/// agent reads one `session/cancel`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupt_stops_only_the_named_running_turn() {
    // Arrange: a running turn the fixture holds.
    let rig = start(FixtureAgent::Steering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;

    // Act: a stop for a turn that is not running, then one for the running turn.
    let (_, stale) = rig
        .send(
            &owner,
            1,
            CommandAction::InterruptTurn {
                target_turn_id: stale_turn(),
            },
        )
        .await;
    let cancels_after_stale = rig.agent_read("session/cancel", None);
    let running_after_stale = rig.owner_runs(&session, &turn);
    let (_, named) = rig
        .send(
            &owner,
            1,
            CommandAction::InterruptTurn {
                target_turn_id: turn.clone(),
            },
        )
        .await;
    rig.until_agent_read("session/cancel", 1).await;
    rig.until_owner_idle(&session).await;
    let cancels = rig.agent_read("session/cancel", None);
    rig.shutdown().await;

    // Assert
    assert!(
        refused_with(&stale, CommandRefusalCode::TurnAlreadyEnded),
        "{stale:?}"
    );
    assert_eq!(cancels_after_stale, 0, "the refused stop sent nothing");
    assert!(running_after_stale, "the running turn kept running");
    assert!(
        matches!(&named, CommandEnding::StopRequested { turn_id, .. } if *turn_id == turn),
        "{named:?}"
    );
    assert_eq!(cancels, 1, "one cancel for the named turn");
}

/// Oracle: R75 and D39 — a rename is answered `Renamed` only once its title event is saved,
/// and the log holds it as the Router's title. This rig has no Central registration, so the
/// title producer is absent and the supervisor refuses the publish ("Central registration has
/// not started"): the title stays among those Central's list does not yet match, for the
/// owner's publisher to retry. The rename calls no agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_saves_the_title_and_leaves_its_publish_pending_without_central() {
    // Arrange
    let rig = start(FixtureAgent::Steering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));

    // Act
    let (_, renamed) = rig
        .send(
            &owner,
            1,
            CommandAction::RenameSession {
                title: TITLE.to_owned(),
            },
        )
        .await;
    let latest = rig.writer.latest_title(&session.key).await.expect("title");
    let unpublished = rig.writer.unpublished_titles().await.expect("titles");
    let prompts = rig.agent_read("session/prompt", None);
    rig.shutdown().await;

    // Assert
    assert!(
        matches!(&renamed, CommandEnding::Renamed { title, .. } if title == TITLE),
        "{renamed:?}"
    );
    assert_eq!(latest.map(|title| title.title), Some(TITLE.to_owned()));
    assert!(
        unpublished
            .titles
            .iter()
            .any(|title| title.session_key == session.key && title.title == TITLE),
        "the publish to Central is still pending: {unpublished:?}"
    );
    assert_eq!(prompts, 0, "a rename calls no agent");
}

/// Oracle: R76 and R77 — no agent this Router drives forks natively, so a fork is refused
/// `ForkUnsupported`; rewind is refused `RewindUnsupported` in M4. Neither reaches the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fork_and_rewind_are_refused_and_reach_no_agent() {
    // Arrange
    let rig = start(FixtureAgent::Steering, 1).await;
    let owner = local_owner(person(1));

    // Act
    let (_, fork) = rig
        .send(&owner, 1, CommandAction::ForkSession { cut_item_id: None })
        .await;
    let (_, rewind) = rig.send(&owner, 1, CommandAction::RewindSession).await;
    let prompts = rig.agent_read("session/prompt", None);
    rig.shutdown().await;

    // Assert
    assert!(
        refused_with(&fork, CommandRefusalCode::ForkUnsupported),
        "{fork:?}"
    );
    assert!(
        refused_with(&rewind, CommandRefusalCode::RewindUnsupported),
        "{rewind:?}"
    );
    assert_eq!(prompts, 0, "nothing reached the agent");
}
