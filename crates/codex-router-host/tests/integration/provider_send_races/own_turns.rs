//! Every delivery while Claude works by itself (T-0244): it does what it does to an idle
//! session, and the agent's own turn has one start and one end.

use super::*;
use collaboration_contracts::SessionEventAttachment;
use session_event_model::{SessionEvent, StopReason, TurnLostReason, TurnOutcome};

async fn attach(host: &ComposedHost, target: &SessionRef) -> SessionEventAttachment {
    let session = serde_json::from_value(serde_json::json!(target)).expect("hub session");
    host.runtime
        .attach_provider_events_for_test(session)
        .await
        .expect("attach to provider events")
}

/// The next turn that starts, and every end seen before it.
async fn next_start(events: &mut SessionEventAttachment, ended: &mut Vec<TurnOutcome>) -> String {
    loop {
        match events.receiver.recv().await.expect("session events").event {
            SessionEvent::TurnStarted { turn_id, .. } => return turn_id,
            SessionEvent::TurnEnded { outcome, .. } => ended.push(outcome),
            SessionEvent::ResyncRequired { .. } => panic!("hub resynced"),
            _ => {}
        }
    }
}

async fn next_end(events: &mut SessionEventAttachment) -> (String, TurnOutcome) {
    loop {
        match events.receiver.recv().await.expect("session events").event {
            SessionEvent::TurnEnded { turn_id, outcome } => return (turn_id, outcome),
            SessionEvent::ResyncRequired { .. } => panic!("hub resynced"),
            _ => {}
        }
    }
}

fn ended(stop_reason: StopReason) -> TurnOutcome {
    TurnOutcome::Ended {
        stop_reason,
        local_cause: None,
    }
}

/// Before each own answer the fixture sends what must open no turn: a result without work, a
/// plan, a title, a list of commands and a late change of an old tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_own_turn_has_one_start_and_ends_with_the_agents_mark() {
    let host = ComposedHost::start(&["own-turns"]).await;
    let target = host.create(&human("race-owner")).await;
    let mut events = attach(&host, &target).await;

    // Act: two own turns, one directly after the other.
    let mut seen = Vec::new();
    for number in 1..=2 {
        release(&host.receipt, &format!("own-turn-{number}"));
        let mut before = Vec::new();
        let started = next_start(&mut events, &mut before).await;
        release(&host.receipt, &format!("own-turn-end-{number}"));
        let (turn, outcome) = next_end(&mut events).await;
        seen.push((before, started == turn, outcome));
    }
    let kept = host.shutdown().await;

    let one = (Vec::new(), true, ended(StopReason::EndTurn));
    assert_eq!(seen, [one.clone(), one]);
    kept.assert_stopped();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_and_queue_send_the_message_at_once_and_end_the_own_turn() {
    for delivery in [MessageDelivery::Auto, MessageDelivery::Queue] {
        // Arrange
        let mut host = ComposedHost::start(&["own-turns", "first-turn-ends-max-tokens"]).await;
        host.delivery = delivery;
        let owner = human("race-owner");
        let target = host.create(&owner).await;
        let mut events = attach(&host, &target).await;
        release(&host.receipt, "own-turn-1");
        next_start(&mut events, &mut Vec::new()).await;

        // Act: the agent still works by itself when the message comes. The mark of that work
        // comes while the message's own turn runs, and must not end it.
        let operation = OperationId::generate();
        let answer = host.spawn_prompt(&target, &owner, &operation, FIRST);
        let mut before = Vec::new();
        let prompted = next_start(&mut events, &mut before).await;
        until(|| carrying(&host.receipt, "session/prompt", FIRST) == 1).await;
        release(&host.receipt, "own-turn-end-1");
        release(&host.receipt, "release");
        let end = next_end(&mut events).await;
        let answer = answer.await.expect("send task");
        let kept = host.shutdown().await;
        let receipt = kept.receipt();

        // Assert
        assert_eq!(
            before,
            [ended(StopReason::Unknown(
                StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned()
            ))],
            "{delivery:?}"
        );
        assert_eq!(
            end,
            (prompted, ended(StopReason::MaxTokens)),
            "{delivery:?}"
        );
        assert_eq!(
            send_end(&answer, &operation),
            SendEnd::Prompted,
            "{delivery:?}"
        );
        assert_eq!(submissions(&receipt, FIRST), 1, "{delivery:?}: sent once");
        assert_eq!(recorded(&receipt, "_session/steering"), 0, "{delivery:?}");
        kept.assert_stopped();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_is_refused_and_the_own_turn_goes_on() {
    // Arrange
    let mut host = ComposedHost::start(&["own-turns"]).await;
    host.delivery = MessageDelivery::Steer;
    let owner = human("race-owner");
    let target = host.create(&owner).await;
    let mut events = attach(&host, &target).await;
    release(&host.receipt, "own-turn-1");
    let own_turn = next_start(&mut events, &mut Vec::new()).await;

    // Act
    let refused = host
        .spawn_prompt(&target, &owner, &OperationId::generate(), FIRST)
        .await
        .expect("send task");
    release(&host.receipt, "own-turn-end-1");
    let end = next_end(&mut events).await;
    let kept = host.shutdown().await;
    let receipt = kept.receipt();

    // Assert: the sender still has the message, and hears why.
    let failure = match &refused {
        Err(collaboration_client::ConversationClientError::Client(error)) => {
            error.conversation_failure().expect("a typed refusal")
        }
        other => panic!("a steer without a turn of a prompt is refused: {other:?}"),
    };
    assert_eq!(
        failure.kind,
        collaboration_protocol::ConversationOperationFailureKind::NoActiveTurn
    );
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(submissions(&receipt, FIRST), 0, "nothing was sent");
    assert_eq!(end, (own_turn, ended(StopReason::EndTurn)));
    kept.assert_stopped();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_agent_ends_its_own_turn_as_lost() {
    // Arrange
    let host = ComposedHost::start(&["own-turns"]).await;
    let target = host.create(&human("race-owner")).await;
    let mut events = attach(&host, &target).await;
    release(&host.receipt, "own-turn-1");
    let own_turn = next_start(&mut events, &mut Vec::new()).await;

    // Act: the agent's process ends in the middle of its own work.
    release(&host.receipt, "own-turn-exit");
    let end = next_end(&mut events).await;
    let kept = host.shutdown().await;

    assert_eq!(
        end,
        (
            own_turn,
            TurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired
            }
        )
    );
    kept.assert_stopped();
}
