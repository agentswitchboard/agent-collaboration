//! A steer into the named running turn (R65, D83) through the command owner's port and the
//! real adapter, on each kind of agent: one that steers by a `_session/steering` call, one that
//! steers by a concurrent `session/prompt` (as `agy acp` does), and one that cannot steer.

#![expect(clippy::panic, reason = "An answer other than a steer fails its test.")]

use switchboard_session_calls::{CommandEnding, CommandRefusalCode};

use super::commands::{auto, local_owner, person, start, started, steer};
use super::rig::FixtureAgent;

const RUNNING: &str = "start the turn";
const STEERED: &str = "into the running turn";

/// The turn and item of a `Steered` answer; anything else fails the test.
fn steered(
    ending: &CommandEnding,
) -> (
    switchboard_session_payloads::TurnId,
    switchboard_session_payloads::ItemId,
) {
    match ending {
        CommandEnding::Steered {
            turn_id, item_id, ..
        } => (turn_id.clone(), item_id.clone()),
        other => panic!("expected a steer, got {other:?}"),
    }
}

/// Oracle: R65 and D83 — on the agent that steers by `_session/steering`, an explicit steer
/// naming the running turn is answered `Steered` into that turn, its user message is saved
/// once on that turn, and the agent reads one steering call and no second prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_reaches_the_steering_agent_as_one_steering_call() {
    // Arrange: a running turn the fixture holds.
    let rig = start(FixtureAgent::Steering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;

    // Act
    let (request, ending) = rig.send(&owner, 1, steer(STEERED, &turn)).await;
    rig.until_agent_read("_session/steering", 1).await;
    let logged = rig.logged_user_items(&session, &request).await;
    let still_running = rig.owner_runs(&session, &turn);
    rig.release("release");
    let steering_calls = rig.agent_read("_session/steering", Some(STEERED));
    let prompts = rig.agent_read("session/prompt", None);
    let cancels = rig.agent_read("session/cancel", None);
    rig.shutdown().await;

    // Assert
    let (steered_turn, item_id) = steered(&ending);
    assert_eq!(steered_turn, turn, "into the named running turn");
    let [item] = logged.as_slice() else {
        panic!("one saved user message for the steer: {logged:?}");
    };
    assert_eq!((&item.id, item.turn.as_ref()), (&item_id, Some(&turn)));
    assert!(still_running, "the steer did not end the turn");
    assert_eq!(
        (steering_calls, prompts, cancels),
        (1, 1, 0),
        "one steering call, no second prompt, no cancel"
    );
}

/// Oracle: R65, D83 and D87 — on the agent that steers by a concurrent `session/prompt`, the
/// steer is answered `Steered` into the named turn and reaches the agent as one more
/// `session/prompt` carrying its text, never as `_session/steering`, and the agent's early
/// answer to the first prompt does not end the turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_reaches_the_concurrent_prompt_agent_as_one_more_prompt() {
    // Arrange: a running turn the fixture holds.
    let rig = start(FixtureAgent::Antigravity, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;

    // Act
    let (request, ending) = rig.send(&owner, 1, steer(STEERED, &turn)).await;
    rig.until_agent_read("session/prompt", 2).await;
    let logged = rig.logged_user_items(&session, &request).await;
    let still_running = rig.owner_runs(&session, &turn);
    rig.release("release");
    let steer_prompts = rig.agent_read("session/prompt", Some(STEERED));
    let steering_calls = rig.agent_read("_session/steering", None);
    let cancels = rig.agent_read("session/cancel", None);
    rig.shutdown().await;

    // Assert
    let (steered_turn, item_id) = steered(&ending);
    assert_eq!(steered_turn, turn, "into the named running turn");
    let [item] = logged.as_slice() else {
        panic!("one saved user message for the steer: {logged:?}");
    };
    assert_eq!((&item.id, item.turn.as_ref()), (&item_id, Some(&turn)));
    assert!(still_running, "the early end_turn did not end the turn");
    assert_eq!(
        (steer_prompts, steering_calls, cancels),
        (1, 0, 0),
        "one concurrent prompt carries the steer"
    );
}

/// Oracle: R65 and R74 — on an agent that cannot steer, an explicit steer and an `auto` while
/// a turn runs are both refused `SteerUnsupported` before anything reaches the agent, and
/// nothing is queued in their place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_to_an_agent_that_cannot_steer_is_refused_unsent_and_unqueued() {
    // Arrange: a running turn the fixture holds.
    let rig = start(FixtureAgent::NoSteering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;

    // Act
    let (_, explicit) = rig.send(&owner, 1, steer(STEERED, &turn)).await;
    let (_, by_auto) = rig.send(&owner, 1, auto(STEERED)).await;
    let waiting = rig.waiting(&session).await;
    let prompts = rig.agent_read("session/prompt", None);
    let steering_calls = rig.agent_read("_session/steering", None);
    let still_running = rig.owner_runs(&session, &turn);
    rig.release("release");
    rig.shutdown().await;

    // Assert
    for ending in [&explicit, &by_auto] {
        assert!(
            matches!(
                ending,
                CommandEnding::Refused {
                    reason: CommandRefusalCode::SteerUnsupported,
                    ..
                }
            ),
            "{ending:?}"
        );
    }
    assert!(waiting.is_empty(), "nothing queued: {waiting:?}");
    assert_eq!(
        (prompts, steering_calls),
        (1, 0),
        "nothing reached the agent"
    );
    assert!(still_running, "the running turn is untouched");
}

/// Oracle: T-0185, fix 3 — an agent that steers but waits for the answer to its own ask refuses
/// the prompt for now. The steer's sender is told that the turn is running, not that the agent
/// can't be steered, and the turn goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_to_an_agent_waiting_for_an_answer_is_told_that_the_turn_is_running() {
    // Arrange
    let rig = start(FixtureAgent::AskOpen, 1).await;
    // The agent holds its turn until this signal, which never comes.
    let _held = tokio::net::UnixListener::bind(rig.output_signal_path()).expect("output signal");
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);

    // Act
    let (_, ending) = rig.send(&owner, 1, steer(STEERED, &turn)).await;
    let still_running = rig.owner_runs(&session, &turn);
    let waiting = rig.waiting(&session).await;
    rig.shutdown().await;

    // Assert
    assert!(
        matches!(
            ending,
            CommandEnding::Refused {
                reason: CommandRefusalCode::TurnRunning,
                ..
            }
        ),
        "{ending:?}"
    );
    assert!(still_running, "the running turn is untouched");
    assert!(waiting.is_empty(), "nothing queued: {waiting:?}");
}
