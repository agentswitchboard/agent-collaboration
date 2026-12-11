//! R62 across a Router restart: a prompt the agent took is "placed" until the agent's own
//! output answers it, and a restart in between does not lose it. The restarted owner reads the
//! prompts its log still holds as placed when the hub's view is attached, and settles them on
//! the first answering output of the new run, in the new view's numbering.

use switchboard_session_calls::CommandEnding;
use switchboard_session_log::{CommandEvent, PromptVerb, SessionLogEventPayload};
use switchboard_session_payloads::{CommandReceiptState, Item, ItemId, ItemOrder, TurnId};
use workspace_ids::RequestId;

use crate::support::command_rig::{Rig, TestSession, auto, driver, person, steer, workspace};

async fn receipt_state(
    rig: &Rig,
    session: &TestSession,
    request_id: &RequestId,
) -> CommandReceiptState {
    rig.writer
        .receipt(&session.key, request_id.as_str())
        .await
        .expect("receipt read")
        .expect("the request is on record")
        .state
}

/// How many "seen at the agent" events the log holds for `request_id`.
async fn seen_events(rig: &Rig, session: &TestSession, request_id: &RequestId) -> usize {
    rig.writer
        .request_events(&session.key, request_id.as_str())
        .await
        .expect("request events")
        .iter()
        .filter(|event| {
            matches!(
                event.record.payload,
                SessionLogEventPayload::Command {
                    command: CommandEvent::SeenAtAgent
                }
            )
        })
        .count()
}

/// The user message the log saved for `request_id`.
async fn saved_user_item(rig: &Rig, session: &TestSession, request_id: &RequestId) -> Item {
    rig.writer
        .request_events(&session.key, request_id.as_str())
        .await
        .expect("request events")
        .into_iter()
        .find_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemFinished { item } => Some(item),
            _ => None,
        })
        .expect("the user message was saved")
}

fn started(ending: &CommandEnding) -> (TurnId, ItemId) {
    match ending {
        CommandEnding::Started {
            turn_id, item_id, ..
        } => (turn_id.clone(), item_id.clone()),
        other => panic!("expected a start, got {other:?}"),
    }
}

/// Oracle: R62 — a prompt placed before a restart reads `Placed` until the agent's first
/// output on its turn after the restart, then `SeenAtAgent`, recorded once. The restarted
/// owner holds nothing in memory: only the log carries the prompt across.
#[tokio::test]
async fn a_prompt_placed_before_a_restart_is_seen_at_its_first_output_after_it() {
    // Arrange: the agent took the prompt, and the Router restarts before any output.
    let rig = Rig::open().await;
    let session = rig.add_session("restarted", Some(&workspace(1))).await;
    let principal = driver(person(2), &workspace(1));
    let request = rig.new_request_id();
    let ending = rig
        .ending(
            &principal,
            rig.command(&session, &request, auto("answer after the restart")),
        )
        .await;
    let (turn, _) = started(&ending);
    let before_restart = receipt_state(&rig, &session, &request).await;
    let rig = rig.restart().await;
    let after_restart = receipt_state(&rig, &session, &request).await;
    let watched_at_start = rig
        .writer
        .sessions_with_placed_prompts()
        .await
        .expect("placed sessions read");

    // Act: the restarted run's hub view is attached, then the agent's first output on the turn.
    rig.service.agent_output_attached(&session.key, &[]).await;
    rig.service
        .agent_output_placed(&session.key, &turn, ItemOrder::from(0))
        .await;
    rig.service
        .agent_output_placed(&session.key, &turn, ItemOrder::from(1))
        .await;

    // Assert: the restarted owner's start would watch exactly this session, and once its
    // prompt is seen there is nothing left to watch for.
    assert_eq!(watched_at_start, std::slice::from_ref(&session.key));
    assert!(
        rig.writer
            .sessions_with_placed_prompts()
            .await
            .expect("placed sessions read")
            .is_empty()
    );
    assert_eq!(before_restart, CommandReceiptState::Placed);
    assert_eq!(
        after_restart,
        CommandReceiptState::Placed,
        "the restart itself is not an answer"
    );
    assert_eq!(
        receipt_state(&rig, &session, &request).await,
        CommandReceiptState::SeenAtAgent
    );
    assert_eq!(
        seen_events(&rig, &session, &request).await,
        1,
        "seen at the agent once"
    );
}

/// Oracle: R62 for a steer across a restart — the restarted owner anchors the steer after its
/// own user message's place in the new run's view, never at the place the earlier run saved:
/// output before that message answers nothing, output after it answers. The log's read names
/// the steer as a steer into its turn, and the started prompt as a start.
#[tokio::test]
async fn a_steer_placed_before_a_restart_is_anchored_to_its_message_in_the_new_view() {
    // Arrange: a start, then a steer into its running turn; the Router restarts.
    let rig = Rig::open().await;
    let session = rig.add_session("steered", Some(&workspace(1))).await;
    let principal = driver(person(2), &workspace(1));
    let first = rig.new_request_id();
    let (turn, _) = started(
        &rig.ending(&principal, rig.command(&session, &first, auto("start")))
            .await,
    );
    let steered = rig.new_request_id();
    rig.ending(
        &principal,
        rig.command(&session, &steered, steer("and this way", &turn)),
    )
    .await;
    let message = saved_user_item(&rig, &session, &steered).await;
    let rig = rig.restart().await;
    let recorded = rig
        .writer
        .placed_unseen_prompts(&session.key)
        .await
        .expect("placed prompts read");
    // The new run's view holds the steer's message at 5, a place the old run never gave it.
    let replayed = Item {
        order: ItemOrder::from(5),
        ..message.clone()
    };

    // Act
    rig.service
        .agent_output_attached(&session.key, std::slice::from_ref(&replayed))
        .await;
    rig.service
        .agent_output_placed(&session.key, &turn, ItemOrder::from(4))
        .await;
    let before_message = (
        receipt_state(&rig, &session, &first).await,
        receipt_state(&rig, &session, &steered).await,
    );
    rig.service
        .agent_output_placed(&session.key, &turn, ItemOrder::from(6))
        .await;

    // Assert: the log names both prompts, each with its verb, turn and user message.
    let read = recorded
        .iter()
        .map(|prompt| {
            (
                prompt.request_id.as_str(),
                matches!(prompt.verb, PromptVerb::Steer { .. }),
                &prompt.turn_id,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        read,
        [
            (first.as_str(), false, &turn),
            (steered.as_str(), true, &turn)
        ]
    );
    assert_eq!(recorded[1].user_item_id, message.id);
    assert!(
        message.order.get() < 4,
        "the old run's saved place is below 4: {message:?}"
    );
    // Assert: output at 4 answered the start, not the steer anchored after its message at 5.
    assert_eq!(
        before_message,
        (
            CommandReceiptState::SeenAtAgent,
            CommandReceiptState::Placed
        )
    );
    assert_eq!(
        receipt_state(&rig, &session, &steered).await,
        CommandReceiptState::SeenAtAgent
    );
}
