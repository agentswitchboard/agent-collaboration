//! A prompt to an idle session, by `auto` and by an explicit start (R64, R71, R74, B1), through
//! the command owner's port, the real adapter and supervisor, to the steering fixture agent.
//! The fixture never echoes the user message back (no `user_message_chunk` on a prompt), so
//! the hub's echo binding is not exercised here; the typed view is checked to hold the
//! Router's item once.

use super::commands::{auto, local_owner, person, start, start_on, started};
use super::rig::{FixtureAgent, user_sender, user_text};

const FIRST: &str = "hello agent";
const SECOND: &str = "and once more";

/// Oracle: R74 (`auto` on an idle session starts a turn), R71 and B1 (the user message is
/// saved once, at the place the hub gave it, under the Router's item id), R64 (an explicit
/// start acts on the idle state it names). The agent reads each prompt exactly once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_on_an_idle_session_starts_one_turn_with_one_user_message() {
    // Arrange
    let rig = start(FixtureAgent::Steering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));

    // Act: auto on the idle session; the fixture holds the turn.
    let (first_request, first_ending) = rig.send(&owner, 1, auto(FIRST)).await;
    let (first_turn, first_item_id) = started(&first_ending);
    rig.until_agent_read("session/prompt", 1).await;
    let first_logged = rig.logged_user_items(&session, &first_request).await;
    let typed_while_running = rig.typed_user_items(&session).await;
    // Act: the turn ends; an explicit start names the idle state now.
    rig.release("release");
    rig.until_turn_end_logged(&session, &first_turn).await;
    let idle = rig.idle_state(&session).await;
    let (second_request, second_ending) = rig.send(&owner, 1, start_on(SECOND, idle)).await;
    rig.until_agent_read("session/prompt", 2).await;
    let second_logged = rig.logged_user_items(&session, &second_request).await;
    let typed_after = rig.typed_user_items(&session).await;
    let prompted_first = rig.agent_read("session/prompt", Some(FIRST));
    let prompted_second = rig.agent_read("session/prompt", Some(SECOND));
    let steers = rig.agent_read("_session/steering", None);
    rig.shutdown().await;

    // Assert: auto started a turn; its message is saved once, where the hub placed it.
    let [first_item] = first_logged.as_slice() else {
        panic!("one saved user message for the auto prompt: {first_logged:?}");
    };
    assert_eq!(
        first_item.id, first_item_id,
        "the answer names the saved item"
    );
    assert_eq!(first_item.turn.as_ref(), Some(&first_turn));
    assert_eq!(user_text(first_item), Some(FIRST));
    assert_eq!(user_sender(first_item), Some(person(1).as_str()));
    let [typed_first] = typed_while_running.as_slice() else {
        panic!("one user message in the hub's typed view: {typed_while_running:?}");
    };
    assert_eq!(
        (&typed_first.id, typed_first.order),
        (&first_item.id, first_item.order),
        "the log saved the message at the place the hub gave it"
    );
    // Assert: the explicit start on the named idle state started a new turn.
    let (second_turn, second_item_id) = started(&second_ending);
    assert_ne!(second_turn, first_turn);
    let [second_item] = second_logged.as_slice() else {
        panic!("one saved user message for the explicit start: {second_logged:?}");
    };
    assert_eq!(second_item.id, second_item_id);
    let typed_ids: Vec<_> = typed_after.iter().map(|item| item.id.clone()).collect();
    assert_eq!(typed_ids, [first_item_id, second_item_id], "each once");
    // Assert: the agent read each prompt once, as a prompt.
    assert_eq!((prompted_first, prompted_second, steers), (1, 1, 0));
}
