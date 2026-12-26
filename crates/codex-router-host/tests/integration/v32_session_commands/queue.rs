//! The waiting list through the command owner's port (R66, R67): prompts queued while a turn
//! runs, changed by name and version (send now, delete, pull back), and the turn-end watch the
//! composition starts, which runs the next waiting prompt through the real adapter once the
//! agent ends the running turn.

#![expect(
    clippy::panic,
    reason = "An answer other than the expected one fails its test."
)]

use std::num::NonZeroU32;

use switchboard_session_calls::{CommandAction, CommandEnding, PulledBackPart, QueueChange};
use workspace_ids::RequestId;

use super::commands::{auto, local_owner, person, queue, start, started};
use super::rig::{FixtureAgent, user_text};

const RUNNING: &str = "the running turn";
const SEND_NOW: &str = "send me now";
const DELETE: &str = "delete me";
const PULL_BACK: &str = "pull me back";
const RUN_AFTER: &str = "run me after";

const FIRST_VERSION: NonZeroU32 = NonZeroU32::MIN;

/// The queue change a `QueueChanged` answer names; anything else fails the test.
fn queue_change(ending: CommandEnding) -> QueueChange {
    match ending {
        CommandEnding::QueueChanged { change, .. } => change,
        other => panic!("expected a queue change, got {other:?}"),
    }
}

/// Oracle: R66 ("queued while a turn runs; the next waiting prompt runs when it ends") and
/// R67 (each change names its entry and version: pull back returns the parts, delete removes
/// it, send now releases it to run first). Nothing queued reaches the agent while the turn
/// runs; after it ends, the agent reads the released prompt, then the next, and never the
/// deleted or pulled-back ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_prompts_change_by_name_and_run_when_the_turn_ends() {
    // Arrange: a running turn the fixture holds, and four prompts queued behind it.
    let rig = start(FixtureAgent::NoSteering, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    started(&running);
    rig.until_agent_read("session/prompt", 1).await;
    let mut queued: Vec<(RequestId, CommandEnding)> = Vec::new();
    for words in [SEND_NOW, DELETE, PULL_BACK, RUN_AFTER] {
        queued.push(rig.send(&owner, 1, queue(words)).await);
    }
    let [send_now, delete, pull_back, run_after] = [0, 1, 2, 3].map(|at| queued[at].0.clone());

    // Act: change three entries by name while the turn runs.
    let (_, pulled) = rig
        .send(
            &owner,
            1,
            CommandAction::PullBackQueued {
                target_request_id: pull_back.clone(),
                expected_version: FIRST_VERSION,
            },
        )
        .await;
    let (_, deleted) = rig
        .send(
            &owner,
            1,
            CommandAction::DeleteQueued {
                target_request_id: delete.clone(),
                expected_version: FIRST_VERSION,
            },
        )
        .await;
    let (_, released) = rig
        .send(
            &owner,
            1,
            CommandAction::SendQueuedNow {
                target_request_id: send_now.clone(),
                expected_version: FIRST_VERSION,
            },
        )
        .await;
    let waiting_while_running = rig.waiting(&session).await;
    let prompted_while_running = rig.prompted_texts();
    // Act: the agent ends the running turn; the turn-end watch runs what waits.
    rig.release("release");
    rig.until_agent_read("session/prompt", 3).await;
    let send_now_logged = rig.until_user_item_logged(&session, &send_now).await;
    let run_after_logged = rig.until_user_item_logged(&session, &run_after).await;
    rig.until_owner_idle(&session).await;
    let waiting_after = rig.waiting(&session).await;
    let prompted = rig.prompted_texts();
    let cancels = rig.agent_read("session/cancel", None);
    rig.shutdown().await;

    // Assert: each prompt was queued at its own place, version 1.
    let mut orders = Vec::new();
    for (request_id, ending) in &queued {
        match ending {
            CommandEnding::Queued { order, version, .. } => {
                assert_eq!(*version, FIRST_VERSION, "{request_id}");
                orders.push(order.get());
            }
            other => panic!("{request_id} was not queued: {other:?}"),
        }
    }
    assert!(
        orders.is_sorted() && orders.len() == 4,
        "FIFO places: {orders:?}"
    );
    // Assert: each change answered as asked.
    assert_eq!(
        queue_change(pulled),
        QueueChange::PulledBack {
            parts: vec![PulledBackPart::Text {
                text: PULL_BACK.to_owned()
            }]
        }
    );
    assert_eq!(queue_change(deleted), QueueChange::Deleted);
    assert_eq!(queue_change(released), QueueChange::Released);
    let waiting_ids: Vec<_> = waiting_while_running
        .iter()
        .map(|entry| (entry.request_id.clone(), entry.version))
        .collect();
    assert_eq!(
        waiting_ids,
        [(send_now.clone(), 2), (run_after.clone(), 1)],
        "the released entry waits for the turn, at its new version"
    );
    assert_eq!(
        prompted_while_running,
        [RUNNING],
        "nothing ran while the turn ran"
    );
    // Assert: the turn end ran the released prompt, then the next, each once.
    assert_eq!(prompted, [RUNNING, SEND_NOW, RUN_AFTER]);
    let saved: Vec<_> = send_now_logged
        .iter()
        .chain(&run_after_logged)
        .map(|item| user_text(item))
        .collect();
    assert_eq!(saved, [Some(SEND_NOW), Some(RUN_AFTER)]);
    assert!(waiting_after.is_empty(), "{waiting_after:?}");
    assert_eq!(cancels, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_keeps_three_waiting_prompts_paused_through_the_real_turn_end() {
    let rig = start(FixtureAgent::Antigravity, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;
    for text in [SEND_NOW, DELETE, RUN_AFTER] {
        let (_, reply) = rig.send(&owner, 1, queue(text)).await;
        assert!(matches!(reply, CommandEnding::Queued { .. }), "{reply:?}");
    }
    let (_, closed) = rig.send(&owner, 1, CommandAction::CloseSession).await;
    assert!(matches!(closed, CommandEnding::Closed { .. }), "{closed:?}");
    rig.until_turn_end_logged(&session, &turn).await;
    let waiting = rig.waiting(&session).await;
    assert_eq!(waiting.len(), 3);
    assert!(
        waiting
            .iter()
            .all(|entry| entry.state == switchboard_session_log::WaitingState::Paused)
    );
    assert_eq!(rig.prompted_texts(), vec![RUNNING]);
    let (_, reopened) = rig.send(&owner, 1, CommandAction::ReopenSession).await;
    assert!(
        matches!(reopened, CommandEnding::Reopened { .. }),
        "{reopened:?}"
    );
    assert_eq!(rig.waiting(&session).await, waiting);
    let (_, sent) = rig.send(&owner, 1, auto("after close")).await;
    let (turn, _) = started(&sent);
    rig.until_turn_end_logged(&session, &turn).await;
    let (_, resumed) = rig.send(&owner, 1, CommandAction::ResumeQueue).await;
    assert_eq!(queue_change(resumed), QueueChange::Resumed);
    rig.until_agent_read("session/prompt", 5).await;
    assert_eq!(
        rig.prompted_texts(),
        vec![RUNNING, "after close", SEND_NOW, DELETE, RUN_AFTER]
    );
    rig.shutdown().await;
}
