//! Exercise both orders of a saved provider turn end and the command owner's watch.

#![expect(
    clippy::expect_used,
    reason = "A missing fixture event, owner or receipt fails the joined test."
)]

use std::time::Duration;

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationPromptRequest, MessageDelivery, OperationId, ProviderIdentity,
};
use provider_session_machines::session_turn_machine::SessionTurn;
use router_clock::RuntimeClock;
use switchboard_session_calls::CommandEnding;
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::{TurnId, WaitingReason};
use switchboard_session_read_service::WaitingReasonPort;
use workspace_ids::RequestId;

use super::commands::{local_owner, person, queue, start};
use super::rig::{FixtureAgent, Rig, RigSession};

const FOREGROUND: &str = "started by another client";
const FOLLOW_UP: &str = "run when idle";

/// The first command-service request queues behind a turn started outside that service.
async fn waiting_behind_provider_turn() -> (Rig, RigSession, TurnId, RequestId) {
    let rig = start(FixtureAgent::NoSteering, 1).await;
    let session = rig.session(1);
    let owner = ProviderIdentity::try_human("mac-owner".to_owned()).expect("local owner");
    rig.supervisor
        .prompt(ConversationPromptRequest {
            operation_id: OperationId::generate(),
            input_id: None,
            target: session.target.clone(),
            generation: None,
            requested_by: owner.clone(),
            approver: owner,
            prompt: serde_json::from_value(
                serde_json::json!({"kind":"humanUser","text":FOREGROUND}),
            )
            .expect("prompt"),
            delivery: MessageDelivery::Auto,
        })
        .await
        .expect("foreground admitted");
    rig.until_agent_read("session/prompt", 1).await;
    let mut snapshots = rig
        .supervisor
        .owner_session_snapshots(&session.target)
        .expect("owner");
    let turn = loop {
        if let SessionTurn::Running { turn } = snapshots.borrow_and_update().turn {
            break turn;
        }
        snapshots.changed().await.expect("foreground started");
    };
    let turn = turn.0.to_string().parse().expect("turn id");
    let (request, reply) = rig.send(&local_owner(person(1)), 1, queue(FOLLOW_UP)).await;
    assert!(matches!(reply, CommandEnding::Queued { .. }), "{reply:?}");
    assert_eq!(rig.prompted_texts(), [FOREGROUND]);
    (rig, session, turn, request)
}

async fn assert_follow_up(rig: &Rig, session: &RigSession, request: &RequestId) {
    rig.until_agent_read("session/prompt", 2).await;
    let items = rig.until_user_item_logged(session, request).await;
    rig.until_owner_idle(session).await;
    assert_eq!(items.len(), 1);
    assert!(rig.waiting(session).await.is_empty());
    assert_eq!(rig.prompted_texts(), [FOREGROUND, FOLLOW_UP]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn attaching_after_the_saved_end_dispatches_without_another_command() {
    let (mut rig, session, turn, request) = waiting_behind_provider_turn().await;
    // Keep the provider and the writer running, with no listener to receive the end.
    rig.stop_command_owner().await;
    rig.release("release");
    rig.until_turn_end_logged(&session, &turn).await;
    rig.until_owner_idle(&session).await;
    assert_eq!(rig.prompted_texts(), [FOREGROUND]);
    assert!(matches!(rig.waiting(&session).await.as_slice(), [e] if e.request_id == request));

    rig.restart_command_owner().await;
    assert_follow_up(&rig, &session, &request).await;
    rig.shutdown().await;
}

/// The fresh command owner's first TurnRunning report proves it has attached before the end.
async fn hold_the_idle_snapshot(expire: bool) {
    let (mut rig, session, turn, request) = waiting_behind_provider_turn().await;
    rig.clock
        .advance(Duration::from_millis(1))
        .expect("separate the new command owner");
    rig.restart_command_owner().await;
    let mut waiting = rig.service.subscribe(&session.key);
    drop(
        waiting
            .wait_for(|state| {
                state
                    .as_ref()
                    .is_some_and(|w| w.reason == WaitingReason::TurnRunning)
            })
            .await
            .expect("watch attached to running turn"),
    );
    let (published, release) = rig
        .supervisor
        .owner_door(&session.target.endpoint)
        .expect("fixture door")
        .preparation_fixture
        .pause_terminal_publication();
    // Separate this deadline from the title publisher's initial five-second wait.
    let budget = Duration::from_secs(5);
    rig.clock
        .not_due_check_now(rig.clock.monotonic_now() + budget)
        .await;
    rig.clock
        .advance(Duration::from_millis(1))
        .expect("move past startup");
    let deadline = rig.clock.monotonic_now() + budget;
    rig.release("release");
    published.await.expect("turn end offered");
    rig.until_turn_end_logged(&session, &turn).await;
    rig.clock.not_due_check_now(deadline).await;
    assert!(rig.owner_runs(&session, &turn));
    assert_eq!(rig.prompted_texts(), [FOREGROUND]);

    if expire {
        rig.clock.advance(budget).expect("snapshot deadline");
        // The command owner must unlock by this deadline even while the owner is held.
        let guard = rig.service.hold_command_owner_for_test(&session.key).await;
        assert!(
            waiting
                .borrow()
                .as_ref()
                .is_some_and(|w| w.reason == WaitingReason::TurnRunning)
        );
        assert!(matches!(rig.waiting(&session).await.as_slice(),
            [e] if e.request_id == request && e.state == WaitingState::Queued));
        assert_eq!(rig.prompted_texts(), [FOREGROUND]);
        drop(guard);
        rig.clock.advance(budget).expect("late idle snapshot");
    }
    release.send(()).expect("allow the idle snapshot");
    assert_follow_up(&rig, &session, &request).await;
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_saved_end_before_the_idle_snapshot_starts_the_next_prompt_once() {
    hold_the_idle_snapshot(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_snapshot_releases_the_command_lock_then_idle_starts_the_prompt() {
    hold_the_idle_snapshot(true).await;
}
