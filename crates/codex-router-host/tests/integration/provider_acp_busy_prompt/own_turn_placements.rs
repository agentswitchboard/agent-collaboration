//! A `session/prompt` while Claude works by itself (T-0244). The session looks busy to the ACP
//! client, but there is no turn of a prompt that could take a steer: the message has to reach
//! the agent as a prompt, once.

use super::acp_busy_host::{AcpBusyHost, BusyAgent, HubTurns, agent_frames};
use session_event_model::{SessionEvent, SessionItemKind, StopReason};

const MESSAGE: &str = "sent while the agent works by itself";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_during_the_agents_own_turn_reaches_the_agent_as_a_prompt() {
    // Arrange: nobody sent anything yet, and the agent starts to answer by itself.
    let mut host = AcpBusyHost::start(&BusyAgent::SendRace(&["own-turns"])).await;
    let mut attached = host.attach_events().await;
    host.release("own-turn-1");
    let own_turn = loop {
        match attached
            .receiver
            .recv()
            .await
            .expect("session events")
            .event
        {
            SessionEvent::TurnStarted { turn_id, .. } => break turn_id,
            SessionEvent::ResyncRequired { .. } => panic!("hub resynced before the own turn"),
            _ => {}
        }
    };

    // Act
    host.release("release");
    host.send_prompt(3, MESSAGE).await;
    let answer = host.response(3).await;
    let turns = HubTurns::from_observed(&host.hub_events().await);
    let prompts = agent_frames(&host.receipt, "session/prompt", Some(MESSAGE));
    let steers = agent_frames(&host.receipt, "_session/steering", None);
    let cancels = agent_frames(&host.receipt, "session/cancel", None);
    let mut own_text = Vec::new();
    while let Ok(event) = attached.receiver.try_recv() {
        if let SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } = event.event
            && item.kind == SessionItemKind::AgentMessage
        {
            own_text.extend(item.text);
        }
    }
    let stopped = host.shutdown().await;

    // Assert: one prompt, answered at the end of its own turn.
    assert_eq!(prompts, 1, "the message reached the agent once: {answer}");
    assert_eq!((steers, cancels), (0, 0), "no steer and no cancel");
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    // Assert: the agent's own turn gave way to it, with its text.
    assert_eq!(
        turns.stop_reason_of(&own_turn),
        Some(&StopReason::Unknown(
            StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned()
        )),
        "{turns:?}"
    );
    assert_eq!(
        turns.started.len(),
        2,
        "the own turn and the prompt's: {turns:?}"
    );
    assert!(
        own_text.iter().any(|text| text == "own answer 1"),
        "{own_text:?}"
    );
    stopped.expect("Host shutdown");
}
