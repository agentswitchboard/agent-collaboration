//! Antigravity through the real Host (DEL-12 Slices 1–2, D83, D87): an agent
//! that steers by a second `session/prompt`, as `agy acp` does, settling the
//! first prompt RPC `end_turn` at once while its tool runs on. The fixture
//! (`antigravity-acp-agent.ts`) reproduces the steering timeline of the
//! real-session record; its held turn ends `max_tokens` on release.

use super::acp_busy_host::{AcpBusyHost, BusyAgent, HubTurns, agent_frames, until_agent_read};
use session_event_model::{SessionEvent, StopReason};

const FIRST: &str = "first";
const SECOND: &str = "second";

/// Oracle: D83 "a steer goes only into a running turn" and V10 "the steer
/// succeeds on the original running turn without interrupting or cutting the
/// answer short". The busy message reaches the agent as one concurrent
/// `session/prompt` (never `_session/steering`), the running turn accepts it,
/// the agent's early `end_turn` on the first RPC does not end the turn, and
/// both callers are answered at the turn's own end with its `max_tokens`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_steer_joins_the_running_turn_despite_the_early_end_turn() {
    // Arrange
    let mut host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let mut events = host.attach_events().await.receiver;
    host.send_prompt(3, FIRST).await;
    until_agent_read(&host.receipt, "session/prompt", 1).await;
    let foreground_turn = loop {
        let event = events.recv().await.expect("foreground session events");
        if let SessionEvent::TurnStarted { turn_id, .. } = event.event {
            break turn_id;
        }
    };

    // Act: the busy prompt; wait until the running turn accepted it.
    host.send_prompt(4, SECOND).await;
    until_agent_read(&host.receipt, "session/prompt", 2).await;
    loop {
        let event = events.recv().await.expect("acceptance session events");
        match event.event {
            SessionEvent::InputAccepted { turn_id, .. } if turn_id == foreground_turn => break,
            SessionEvent::TurnEnded { .. } | SessionEvent::ResyncRequired { .. } => {
                panic!(
                    "the early end_turn must not end the turn: {:?}",
                    event.event
                )
            }
            _ => {}
        }
    }
    let first_answered_early = host.has_answered(3);
    let second_answered_early = host.has_answered(4);
    host.release("release");
    let first = host.response(3).await;
    let second = host.response(4).await;
    let history = host.hub_events().await;
    let turns = HubTurns::from_observed(&history);
    let mut finished_tool = false;
    let mut answer_after_tool = false;
    for record in &history {
        let event: SessionEvent =
            serde_json::from_value(record["event"].clone()).expect("hub event");
        if let SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } = event {
            match item.kind {
                session_event_model::SessionItemKind::ToolCall {
                    status: session_event_model::ToolCallStatus::Completed,
                    ..
                } => finished_tool = true,
                session_event_model::SessionItemKind::AgentMessage
                    if item.text.as_deref()
                        == Some("[original]\nfirst\n[/original]\n[steer]\nsecond\n[/steer]") =>
                {
                    answer_after_tool = finished_tool
                }
                _ => {}
            }
        }
    }
    assert!(
        answer_after_tool,
        "missing complete ordered answer after tool completion: {history:?}"
    );
    let steer_prompts = agent_frames(&host.receipt, "session/prompt", Some(SECOND));
    let extension_steers = agent_frames(&host.receipt, "_session/steering", None);
    let cancels = agent_frames(&host.receipt, "session/cancel", None);
    let stopped = host.shutdown().await;

    // Assert: the steer rode one concurrent prompt into the running turn.
    assert_eq!(steer_prompts, 1, "one concurrent prompt carries the steer");
    assert_eq!(extension_steers, 0, "agy has no _session/steering");
    assert!(
        !first_answered_early,
        "the early end_turn did not answer the turn"
    );
    assert!(!second_answered_early, "the steer waits for the turn's end");
    assert_eq!(turns.started.len(), 1, "no other turn starts: {turns:?}");
    let running_turn = turns.started[0].0.as_str();
    assert!(
        turns.accepted.iter().any(|(_, turn)| turn == running_turn),
        "the running turn accepted the steer: {turns:?}"
    );
    // Assert: the turn ended once, with the last RPC's max_tokens.
    assert_eq!(
        turns.stop_reason_of(running_turn),
        Some(&StopReason::MaxTokens),
        "{turns:?}"
    );
    assert_eq!(first["result"]["stopReason"], "max_tokens", "{first}");
    assert_eq!(second["result"]["stopReason"], "max_tokens", "{second}");
    assert_eq!(cancels, 0, "no cancel");
    stopped.expect("Host shutdown");
}

/// Oracle: D83 "with no running turn ... nothing is done in its place and the
/// caller is told the error, why, and the valid moves." A named steer to an
/// idle Antigravity session is refused by the Router before anything reaches
/// the agent: no prompt and no steer frame is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_steer_to_an_idle_antigravity_session_is_refused_unsent() {
    // Arrange
    let host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let prompts_before = agent_frames(&host.receipt, "session/prompt", None);

    // Act
    let refused = host.named_steer("steer into nothing").await;
    let prompts_after = agent_frames(&host.receipt, "session/prompt", None);
    let extension_steers = agent_frames(&host.receipt, "_session/steering", None);
    let stopped = host.shutdown().await;

    // Assert
    let refusal = format!("{refused:?}");
    assert!(
        refusal.contains("NoActiveTurn") || refusal.contains("noActiveTurn"),
        "an idle steer is refused as no active turn: {refusal}"
    );
    assert_eq!(
        (prompts_before, prompts_after),
        (0, 0),
        "nothing was prompted"
    );
    assert_eq!(extension_steers, 0, "nothing was steered");
    stopped.expect("Host shutdown");
}

/// Oracle: real-session step 6 — `session/cancel` during a running tool ends
/// the turn `cancelled` and the agent answers every outstanding prompt RPC
/// `cancelled`. With a steer outstanding, the turn still ends once, cancelled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_steered_antigravity_turn_ends_it_once_cancelled() {
    // Arrange
    let mut host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let mut events = host.attach_events().await.receiver;
    host.send_prompt(3, FIRST).await;
    until_agent_read(&host.receipt, "session/prompt", 1).await;
    host.send_prompt(4, SECOND).await;
    until_agent_read(&host.receipt, "session/prompt", 2).await;
    loop {
        let event = events.recv().await.expect("acceptance session events");
        if matches!(event.event, SessionEvent::InputAccepted { .. }) {
            break;
        }
    }

    // Act
    host.send_cancel().await;
    let first = host.response(3).await;
    let second = host.response(4).await;
    let turns = HubTurns::from_observed(&host.hub_events().await);
    let cancels = agent_frames(&host.receipt, "session/cancel", None);
    let stopped = host.shutdown().await;

    // Assert
    assert_eq!(cancels, 1, "one cancel reached the agent");
    assert_eq!(turns.started.len(), 1, "{turns:?}");
    assert_eq!(
        turns.stop_reason_of(turns.started[0].0.as_str()),
        Some(&StopReason::Cancelled),
        "{turns:?}"
    );
    assert_eq!(first["result"]["stopReason"], "cancelled", "{first}");
    assert_eq!(second["result"]["stopReason"], "cancelled", "{second}");
    stopped.expect("Host shutdown");
}

/// Oracle: D1 R3 (no mode asked is Router auto) and the Antigravity mode list:
/// a session the Router opens lands on Antigravity's own `auto` through the
/// standard mode setter, and never on a run-everything mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_router_session_lands_on_antigravitys_own_auto_mode() {
    // Arrange / Act
    let host = AcpBusyHost::start(&BusyAgent::Antigravity).await;
    let frames = super::acp_busy_host::agent_frame_list(&host.receipt);
    let stopped = host.shutdown().await;

    // Assert
    let mode_writes: Vec<_> = frames
        .iter()
        .filter_map(|frame| {
            let method = frame.get("method")?.as_str()?;
            let params = frame.get("params")?;
            match method {
                "session/set_config_option" if params.get("configId")? == "mode" => {
                    params.get("value")?.as_str().map(str::to_owned)
                }
                "session/set_mode" => params.get("modeId")?.as_str().map(str::to_owned),
                _ => None,
            }
        })
        .collect();
    assert_eq!(mode_writes, ["auto"], "frames: {frames:?}");
    stopped.expect("Host shutdown");
}
