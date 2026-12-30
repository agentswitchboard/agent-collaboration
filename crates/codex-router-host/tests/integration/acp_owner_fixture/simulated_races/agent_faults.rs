//! R15 at the real ACP line reader and session-owner entry points.

use super::actor_exit_handoff::RunCheckingSink;
use super::scripted_line_agent::{FaultPoint, KnownSessions, ScriptedLineAgent, WireFault};
use super::{NoInteraction, fixture_prompt};
use crate::acp_owner_fixture::FixtureClient;
use acp_client_runtime::{
    ExternalProviderPromptOutcome, ExternalProviderRuntimeError, ProviderSessionActivity,
    ProviderSettingRequest,
};
use futures_util::FutureExt as _;
use provider_session_machines::{ProviderSettingKind, session_owner::CloseOutcome};
use router_clock::{ManualClock, RuntimeClock as _};
use serde_json::json;
use session_event_model::{SettingApplicationIntent, StopReason};
use std::{sync::Arc, time::Duration};

type ScenarioClient = FixtureClient<NoInteraction>;

const WIRE_BUDGET: Duration = Duration::from_secs(30);
const SCENARIO_ROOT: &str = "/scenario";

async fn connect(
    sessions: KnownSessions,
    clock: Arc<ManualClock>,
) -> (Arc<ScenarioClient>, ScriptedLineAgent, Arc<RunCheckingSink>) {
    let (client_end, agent_end) = tokio::io::duplex(64 * 1024);
    let (agent, agent_task) = ScriptedLineAgent::start_with_sessions(agent_end, sessions);
    let sink = Arc::new(RunCheckingSink::default());
    let client = FixtureClient::initialize_in_process(
        client_end,
        agent_task,
        Arc::new(NoInteraction),
        sink.clone(),
        Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
        clock,
    )
    .await
    .expect("initialize over the scripted agent's wire");
    (Arc::new(client), agent, sink)
}

async fn admit_session(
    clock: Arc<ManualClock>,
) -> (
    Arc<ScenarioClient>,
    ScriptedLineAgent,
    Arc<RunCheckingSink>,
    String,
    KnownSessions,
) {
    let sessions = KnownSessions::default();
    let (client, agent, sink) = connect(sessions.clone(), clock.clone()).await;
    let session = client
        .create_session(SCENARIO_ROOT.into())
        .await
        .expect("create session");
    clock
        .advance(Duration::from_millis(1))
        .expect("separate work deadlines from admission");
    (client, agent, sink, session, sessions)
}

fn scenario_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))
}

fn start_prompt(
    client: &Arc<ScenarioClient>,
    session: &str,
) -> tokio::task::JoinHandle<Result<ExternalProviderPromptOutcome, ExternalProviderRuntimeError>> {
    let client = Arc::clone(client);
    let session = session.to_owned();
    tokio::spawn(async move { fixture_prompt(&client, session).await })
}

async fn assert_unloaded(client: &ScenarioClient, sink: &RunCheckingSink, session: &str) {
    sink.unloaded_offered().await;
    assert_eq!(
        client
            .session_activity(session.to_owned())
            .expect("old owner state"),
        ProviderSessionActivity::NotLoaded
    );
}

async fn reconnect_and_prompt(clock: Arc<ManualClock>, session: &str, sessions: KnownSessions) {
    assert!(sessions.lock().expect("known sessions").contains(session));
    let (client, agent, _) = connect(sessions, clock).await;
    let unknown = client
        .load_session("never-created-session".into(), SCENARIO_ROOT.into())
        .await;
    assert!(
        matches!(
            unknown,
            Err(ExternalProviderRuntimeError::ProviderSessionNotFound { code: -32002, .. })
        ),
        "{unknown:?}"
    );
    client
        .load_session(session.to_owned(), SCENARIO_ROOT.into())
        .await
        .expect("the same session loads after reinitializing the connection");
    let prompt = fixture_prompt(&client, session.to_owned())
        .await
        .expect("the reconnected session serves a new prompt");
    assert_eq!(prompt.stop_reason, StopReason::EndTurn);
    assert_eq!(agent.prompt_sessions(), [session]);
    client.shutdown().await;
}

async fn transport_loss_at(point: FaultPoint, wire_fault: WireFault) {
    let clock = scenario_clock();
    let (client, agent, sink, session, sessions) = admit_session(clock.clone()).await;
    agent.fault_at(point, wire_fault);
    if matches!(point, FaultPoint::Cancel) {
        agent.hold_next_prompt();
    }

    let prompt = start_prompt(&client, &session);
    if matches!(point, FaultPoint::Cancel) {
        agent.wait_for_held_prompt().await;
        let closed = client.close_session(session.clone()).await;
        assert!(
            matches!(&closed, Err(ExternalProviderRuntimeError::Operation(message)) if message == CloseOutcome::DrainExpired.human_phrase()),
            "closing during {wire_fault:?}: {closed:?}"
        );
        assert!(
            agent
                .methods()
                .iter()
                .any(|method| method == "session/cancel")
        );
    }
    let prompt = prompt.await.expect("prompt task");
    assert!(
        matches!(prompt, Err(ExternalProviderRuntimeError::TransportFailure)),
        "{point:?}, {wire_fault:?}: {prompt:?}"
    );
    assert_unloaded(&client, &sink, &session).await;
    let retired = fixture_prompt(&client, session.clone()).await;
    assert!(
        matches!(retired, Err(ExternalProviderRuntimeError::LocalNotFound)),
        "{retired:?}"
    );
    client.shutdown().await;
    reconnect_and_prompt(clock, &session, sessions).await;
}

#[test]
fn agent_exit_at_each_turn_point_settles_held_requests_and_allows_reconnect() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async {
        for point in [
            FaultPoint::Prompt,
            FaultPoint::AfterStreamingChunk,
            FaultPoint::Cancel,
        ] {
            transport_loss_at(point, WireFault::Exit).await;
        }
        Ok(())
    });
    simulation.run().expect("exit scenarios complete");
}

async fn silent_close(during_turn: bool) {
    let clock = scenario_clock();
    let (client, agent, sink, session, sessions) = admit_session(clock.clone()).await;
    let mut held_prompt = if during_turn {
        agent.fault_at(FaultPoint::Prompt, WireFault::Silence);
        let prompt = start_prompt(&client, &session);
        agent.received("session/prompt").await;
        agent.fault_at(FaultPoint::Cancel, WireFault::Silence);
        Some(prompt)
    } else {
        agent.fault_at(FaultPoint::Close, WireFault::Silence);
        None
    };
    let mut closing = Box::pin(client.close_session(session.clone()));
    let deadline = clock.monotonic_now().after(WIRE_BUDGET);
    tokio::select! {
        () = async {
            agent.received(if during_turn { "session/cancel" } else { "session/close" }).await;
            clock.not_due_check_now(deadline).await;
        } => {},
        result = &mut closing => panic!("the agent was still silent: {result:?}"),
    }
    if let Some(held_prompt) = held_prompt.as_mut() {
        assert!(
            held_prompt.now_or_never().is_none(),
            "an unanswered prompt waits for a stop or transport loss"
        );
    }
    clock
        .advance(WIRE_BUDGET)
        .expect("expire close at the configured wire deadline");
    let error = closing.await.expect_err("the agent did not confirm close");
    let expected = if during_turn {
        CloseOutcome::DrainExpired
    } else {
        CloseOutcome::OutcomeUnknown
    };
    assert!(
        matches!(&error, ExternalProviderRuntimeError::Operation(message) if message == expected.human_phrase()),
        "expected {expected:?}, got {error:?}"
    );
    if let Some(held_prompt) = held_prompt {
        let result = held_prompt.await.expect("prompt task");
        assert!(
            matches!(result, Err(ExternalProviderRuntimeError::TransportFailure)),
            "{result:?}"
        );
        assert!(
            !agent
                .methods()
                .iter()
                .any(|method| method == "session/close")
        );
    }
    assert_unloaded(&client, &sink, &session).await;
    client.shutdown().await;
    reconnect_and_prompt(clock, &session, sessions).await;
}

async fn silent_cancel() {
    let clock = scenario_clock();
    let (client, agent, _, session, sessions) = admit_session(clock.clone()).await;
    agent.fault_at(FaultPoint::Prompt, WireFault::Silence);
    let mut prompt = start_prompt(&client, &session);
    agent.received("session/prompt").await;
    assert!((&mut prompt).now_or_never().is_none());
    agent.fault_at(FaultPoint::Cancel, WireFault::Silence);
    client
        .cancel_active_prompt(session.clone())
        .await
        .expect("send the cancellation notification");
    let deadline = clock.monotonic_now().after(WIRE_BUDGET);
    tokio::select! {
        () = async {
            agent.received("session/cancel").await;
            clock.not_due_check_now(deadline).await;
        } => {},
        result = &mut prompt => panic!("cancel settled before the confirmation deadline: {result:?}"),
    }
    assert!((&mut prompt).now_or_never().is_none());
    clock
        .advance(WIRE_BUDGET)
        .expect("expire cancel confirmation");
    let result = prompt.await.expect("prompt task");
    assert!(
        matches!(result, Err(ExternalProviderRuntimeError::TransportFailure)),
        "{result:?}"
    );
    assert_eq!(
        client
            .session_activity(session.clone())
            .expect("unconfirmed cancel keeps the turn named"),
        ProviderSessionActivity::Running
    );
    client.shutdown().await;
    reconnect_and_prompt(clock, &session, sessions).await;
}

async fn silent_setting() {
    let clock = scenario_clock();
    let (client, agent, _, session, sessions) = admit_session(clock.clone()).await;
    agent.hold_setting_answers();
    let mut setting = Box::pin(client.set_setting(
        session.clone(),
        ProviderSettingRequest {
            kind: ProviderSettingKind::Effort,
            value: "high".to_owned(),
            intent: SettingApplicationIntent::ExplicitChange,
            expected_model: None,
        },
    ));
    let deadline = clock.monotonic_now().after(WIRE_BUDGET);
    tokio::select! {
        () = async {
            agent.received("session/set_config_option").await;
            clock.not_due_check_now(deadline).await;
        } => {},
        result = &mut setting => panic!("the agent never answered its setting request: {result:?}"),
    }
    clock
        .advance(WIRE_BUDGET)
        .expect("expire setting confirmation");
    let result = setting.await;
    assert!(
        matches!(result, Err(ExternalProviderRuntimeError::SettingOutcomeUnknown {
        provider_session_id, setting: ProviderSettingKind::Effort, value,
    }) if provider_session_id == session && value == "high")
    );
    assert!(client.settings_unresolved(&session));
    client
        .close_session(session.clone())
        .await
        .expect("close the session with an unresolved setting");
    agent.release_setting_answers();
    agent.setting_answers_sent(1).await;
    assert!(matches!(
        client.session_activity(session.clone()),
        Ok(ProviderSessionActivity::NotLoaded)
    ));
    client.shutdown().await;
    reconnect_and_prompt(clock, &session, sessions).await;
}

#[test]
fn agent_silence_at_each_turn_point_settles_on_cancel_or_close_and_allows_recovery() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async {
        silent_cancel().await;
        silent_close(true).await;
        silent_close(false).await;
        silent_setting().await;
        Ok(())
    });
    simulation.run().expect("silence scenarios complete");
}

async fn malformed_reply_at(point: FaultPoint) {
    let (client, agent, _, session, _) = admit_session(scenario_clock()).await;
    agent.fault_at(point, WireFault::MalformedPromptReply);
    if matches!(point, FaultPoint::Cancel) {
        agent.hold_next_prompt();
    }
    let prompt = start_prompt(&client, &session);
    if matches!(point, FaultPoint::Cancel) {
        agent.wait_for_held_prompt().await;
        client
            .cancel_active_prompt(session.clone())
            .await
            .expect("cancel notification was sent");
    }
    let result = prompt.await.expect("prompt task");
    assert!(
        matches!(result, Err(ExternalProviderRuntimeError::TransportFailure)),
        "{point:?}: {result:?}"
    );
    assert_eq!(
        client
            .session_activity(session.clone())
            .expect("session activity"),
        ProviderSessionActivity::Idle
    );
    assert_eq!(
        fixture_prompt(&client, session.clone())
            .await
            .expect("next prompt on the same connection")
            .stop_reason,
        StopReason::EndTurn
    );
    assert!(agent.prompt_sessions().contains(&session));
    client.shutdown().await;
}

#[test]
fn unhandled_claude_notifications_preserve_the_turn_and_the_next_prompt() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async {
        let (client, agent, _, session, _) = admit_session(scenario_clock()).await;
        agent.hold_next_prompt();
        let prompt = start_prompt(&client, &session);
        agent.wait_for_held_prompt().await;

        agent
            .send_notification("auth/status_update", json!({"state":"unauthenticated"}))
            .await;
        agent
            .send_notification("quota/status_update", json!({"pools":[]}))
            .await;
        agent
            .send_replay_chunk(&session, "after notifications")
            .await;
        agent.release_held_prompt().await;

        let first = prompt
            .await
            .expect("prompt task")
            .expect("held prompt ends");
        assert_eq!(first.output, "after notifications");
        assert_eq!(first.stop_reason, StopReason::EndTurn);
        let next = fixture_prompt(&client, session.clone())
            .await
            .expect("same connection accepts another prompt");
        assert_eq!(next.stop_reason, StopReason::EndTurn);
        assert_eq!(agent.prompt_sessions(), [session.clone(), session]);
        client.shutdown().await;
        Ok(())
    });
    simulation.run().expect("notification scenario completes");
}

async fn uncorrelated_malformed_json() {
    let (client, agent, _, session, _) = admit_session(scenario_clock()).await;
    agent.hold_next_prompt();
    let mut prompt = start_prompt(&client, &session);
    agent.wait_for_held_prompt().await;
    let error = agent.send_uncorrelated_malformed_json().await;
    assert_eq!(error.get("id"), Some(&serde_json::Value::Null));
    assert_eq!(error.pointer("/error/code"), Some(&json!(-32700)));
    assert!(
        (&mut prompt).now_or_never().is_none(),
        "the parse error must not settle the held prompt"
    );
    agent.release_held_prompt().await;
    assert_eq!(
        prompt
            .await
            .expect("prompt task")
            .expect("valid correlated reply")
            .stop_reason,
        StopReason::EndTurn
    );
    client.shutdown().await;
}

#[test]
fn agent_malformed_frame_at_each_turn_point_leaves_named_state_and_serves_later_requests() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async {
        uncorrelated_malformed_json().await;
        for point in [
            FaultPoint::Prompt,
            FaultPoint::AfterStreamingChunk,
            FaultPoint::Cancel,
        ] {
            malformed_reply_at(point).await;
            transport_loss_at(point, WireFault::InvalidUtf8).await;
        }
        Ok(())
    });
    simulation
        .run()
        .expect("malformed-frame scenarios complete");
}
