//! A restore that a close superseded while the agent still held its load
//! answer leaves no effect on the session's later runs (review F1, F2;
//! D1b M4, "a result from an older generation changes nothing and is
//! dropped"). All in the simulation: the client, its connection and the
//! in-process agent run on one runtime; each order is decided by what the
//! agent has read and when the test releases its held answers, never by
//! time.

use super::NoInteraction;
use super::scripted_line_agent::{ModeReply, ScriptedLineAgent};
use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ExternalProviderRuntimeError, ProviderBehavior, ProviderTurnInput, SessionRestoreSetup,
    SessionWorkRoots, session_owner_task::SessionOwnerTask,
};
use futures_util::FutureExt as _;
use provider_session_machines::{
    ProviderSettingKind,
    session_lifecycle_machine::{LoadAttempt, RestoreVia, SessionLifecycle},
    session_owner::{
        ConnectionEpoch, ObservationCause, ObservedSetting, OwnerAddress, OwnerEvent,
        OwnerIncarnation, RestoreDisposition, RestorePreparation, RestoreResult,
        SessionOwnerCommand,
    },
};
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use serde_json::{Value, json};
use session_event_model::SessionEvent;
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_harness_contracts::EventRefusal;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[path = "restore_tool_ownership.rs"]
mod tool_ownership;

#[path = "restore_port_fixture.rs"]
mod restore_port_fixture;
use restore_port_fixture::RoutePreparationPorts;

/// A connected client whose one session the agent knows but the client has
/// closed, so the next step is a load.
async fn closed_session(
    clock: Arc<dyn RuntimeClock>,
    behavior: Arc<dyn ProviderBehavior>,
) -> (
    Arc<AgentSessionClient<NoInteraction>>,
    ScriptedLineAgent,
    String,
) {
    closed_session_with_sink(clock, behavior, Arc::new(super::DiscardingSink)).await
}

async fn closed_session_with_sink(
    clock: Arc<dyn RuntimeClock>,
    behavior: Arc<dyn ProviderBehavior>,
    sink: Arc<dyn acp_client_runtime::SessionEventSink>,
) -> (
    Arc<AgentSessionClient<NoInteraction>>,
    ScriptedLineAgent,
    String,
) {
    let (client_end, agent_end) = tokio::io::duplex(64 * 1024);
    let (agent, agent_task) = ScriptedLineAgent::start(agent_end);
    let client = Arc::new(
        AgentSessionClient::initialize_in_process(
            client_end,
            agent_task,
            Arc::new(NoInteraction),
            sink,
            behavior,
            clock,
        )
        .await
        .expect("the connection initializes"),
    );
    let session = client
        .create_session(PathBuf::from("/scenario"))
        .await
        .expect("session/new");
    client
        .close_session(session.clone())
        .await
        .expect("the session closes");
    (client, agent, session)
}

fn restore_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))
}

async fn load_in_mode(
    client: &AgentSessionClient<NoInteraction>,
    session: &str,
    recorded: &str,
) -> Result<RestoreResult, ExternalProviderRuntimeError> {
    client
        .restore(
            session.to_owned(),
            PathBuf::from("/scenario"),
            SessionRestoreSetup {
                requested_mode: Some(recorded.to_owned()),
                ..SessionRestoreSetup::default()
            },
            RestoreVia::Load,
        )
        .await
}

/// A load of `session` recorded in `mode`, run as its own task.
fn spawn_load(
    client: &Arc<AgentSessionClient<NoInteraction>>,
    session: &str,
    mode: Option<&str>,
) -> tokio::task::JoinHandle<Result<(), ExternalProviderRuntimeError>> {
    let client = Arc::clone(client);
    let session = session.to_owned();
    let setup = SessionRestoreSetup {
        requested_mode: mode.map(str::to_owned),
        ..SessionRestoreSetup::default()
    };
    tokio::spawn(async move {
        client
            .restore(session, PathBuf::from("/scenario"), setup, RestoreVia::Load)
            .await
            .map(|_admitted| ())
    })
}

/// Resolves once the agent has read `count` session/load requests.
async fn loads_read(agent: &ScriptedLineAgent, count: usize) {
    while agent
        .methods()
        .iter()
        .filter(|method| *method == "session/load")
        .count()
        < count
    {
        agent.received("session/load").await;
        tokio::task::yield_now().await;
    }
}

/// Oracle: review F1 and owner Decision 3 with D1b M4 (wrong build: the
/// restore writes its recorded mode without its load attempt's claim). A
/// load of a session recorded in default reaches the agent, which holds
/// its answer; the session is closed meanwhile. Released, the agent's
/// answer says the session came back in auto, but the ended attempt sends
/// no mode change, and its load ends as released.
#[test]
fn a_restore_a_close_superseded_sends_no_mode_change() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async move {
        // Arrange
        let (client, agent, session) = closed_session(
            restore_clock(),
            Arc::new(crate::test_behavior::TestProviderBehavior),
        )
        .await;
        agent.restore_in_mode("auto");
        agent.hold_load_answers();
        let loading = spawn_load(&client, &session, Some("default"));
        loads_read(&agent, 1).await;

        // Act: the close wins while the agent holds the load's answer.
        client
            .close_session(session.clone())
            .await
            .expect("the loading session closes");
        agent.release_load_answers();
        let loaded = loading.await.expect("load task");

        // Assert
        assert!(
            matches!(loaded, Err(ExternalProviderRuntimeError::SessionReleased)),
            "the superseded load ends as released: {loaded:?}"
        );
        assert_eq!(
            agent.mode_sets(),
            Vec::<String>::new(),
            "the ended load attempt changed the session's mode at the agent"
        );
        Ok(())
    });
    simulation.run().expect("the scenario completes");
}

/// Oracle: review F2 and the run-ownership contract (wrong build: the
/// stale completion removes the session from request routing). Load A
/// reaches the agent, which holds its answer; a close ends it and load B
/// starts. A's late completion is dropped, B loads, and a permission
/// request the agent sends for the session afterwards still reaches the
/// client's handler instead of being refused as an unknown session.
#[test]
fn a_superseded_restores_late_completion_leaves_the_newer_runs_routing() {
    let mut simulation = turmoil::Builder::new().build();
    simulation.client("router", async move {
        // Arrange
        let (client, agent, session) = closed_session(
            restore_clock(),
            Arc::new(crate::test_behavior::TestProviderBehavior),
        )
        .await;
        agent.hold_load_answers();
        let first = spawn_load(&client, &session, None);
        loads_read(&agent, 1).await;
        client
            .close_session(session.clone())
            .await
            .expect("the loading session closes");
        let second = spawn_load(&client, &session, None);
        loads_read(&agent, 2).await;

        // Act
        agent.release_load_answers();
        let first_loaded = first.await.expect("first load task");
        let second_loaded = second.await.expect("second load task");
        let response = agent.request_permission(&session).await;

        // Assert
        assert!(
            matches!(
                first_loaded,
                Err(ExternalProviderRuntimeError::SessionReleased)
            ),
            "{first_loaded:?}"
        );
        assert!(second_loaded.is_ok(), "{second_loaded:?}");
        assert_ne!(
            response
                .pointer("/error/code")
                .and_then(serde_json::Value::as_i64),
            Some(-32601),
            "the newer run's request was refused as an unknown session: {response}"
        );
        Ok(())
    });
    simulation.run().expect("the scenario completes");
}

#[tokio::test]
async fn a_different_set_reply_keeps_the_restored_session_usable() {
    assert_restore_accepts_input_after_set(ModeReply::Selected("auto".to_owned()), Some("auto"))
        .await;
}

#[tokio::test]
async fn an_unconfirmed_set_reply_keeps_the_restored_session_usable() {
    assert_restore_accepts_input_after_set(ModeReply::NoCatalogue, None).await;
}

async fn assert_restore_accepts_input_after_set(reply: ModeReply, actual: Option<&str>) {
    // Arrange: the load initially reports plan, and the saved mode is default.
    let (client, agent, session) = closed_session(
        restore_clock(),
        Arc::new(crate::test_behavior::ClaudeLikeAutoBehavior),
    )
    .await;
    agent.restore_in_mode("plan");
    agent.next_mode_reply(reply);

    // Act: the set's own reply is the source of the post-attempt observation.
    let loaded = load_in_mode(&client, &session, "default")
        .await
        .expect("load");
    let prompt = client
        .submit_with_approval_dispatch_for_input(
            session,
            session_event_model::InputId::generate(),
            ProviderTurnInput::Prompt(session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("next prompt".to_owned())
                    .expect("prompt text"),
            ])),
            (),
            None,
        )
        .await;

    assert_eq!(observed_mode(&loaded), actual);
    assert!(prompt.is_ok(), "{prompt:?}");
    assert_eq!(agent.mode_sets(), ["default"]);
    assert_eq!(
        agent
            .methods()
            .iter()
            .filter(|method| *method == "session/prompt")
            .count(),
        1
    );
    client.shutdown().await;
}

/// A silent optional setter stops delaying activation at the injected
/// deadline, and excludes only overlapping restore setters.
#[tokio::test]
async fn a_silent_restore_setter_allows_input_and_a_same_session_reload() {
    let clock = restore_clock();
    let (client, agent, session) = closed_session(
        clock.clone(),
        Arc::new(crate::test_behavior::ClaudeLikeAutoBehavior),
    )
    .await;
    agent.restore_in_mode("plan");
    agent.hold_setting_answers();
    clock
        .advance(Duration::from_millis(1))
        .expect("separate restore from the previous close deadline");
    let first_restore = load_in_mode(&client, &session, "default");
    let mut first_restore = Box::pin(first_restore);
    let response_wait = Duration::from_secs(30);
    let deadline = clock.monotonic_now().after(response_wait);
    tokio::select! {
        () = async {
            agent.received("session/set_config_option").await;
            clock.not_due_check_now(deadline).await;
        } => {},
        result = &mut first_restore => panic!("the optional setter had not settled: {result:?}"),
    }
    clock.advance(response_wait).expect("reach the deadline");
    let first = first_restore
        .await
        .expect("a silent setter does not make load fail");
    assert_eq!(observed_mode(&first), None);
    assert_eq!(
        first.observed[&ProviderSettingKind::Mode].cause,
        Some(ObservationCause::NoAnswer)
    );
    prompt_restored_session(&client, &session).await;
    client
        .close_session(session.clone())
        .await
        .expect("close the active first run");

    let second_restore = load_in_mode(&client, &session, "default");
    let mut second_restore = Box::pin(second_restore);
    let second = tokio::select! {
        result = &mut second_restore => result.expect("the earlier setter cannot hold reload"),
        () = agent.mode_sets_received(2) => panic!("the next restore sent an overlapping setter"),
    };
    assert!(second.attempt.generation.number() > first.attempt.generation.number());
    assert_eq!(observed_mode(&second), None);
    assert_eq!(
        second.observed[&ProviderSettingKind::Mode].cause,
        Some(ObservationCause::NoAnswer)
    );
    prompt_restored_session(&client, &session).await;
    assert_eq!(
        agent.prompt_sessions(),
        [session.as_str(), session.as_str()]
    );

    agent.release_setting_answers();
    agent.setting_answers_sent(1).await;
    let _barrier = agent.request_permission(&session).await;
    assert_eq!(
        client
            .settings_catalog(&session)
            .expect("live catalog")
            .effective_settings()
            .mode,
        None
    );
    assert_eq!(agent.mode_sets(), ["default"]);
    assert_eq!(
        agent.prompt_sessions(),
        [session.as_str(), session.as_str()]
    );
    client
        .close_session(session.clone())
        .await
        .expect("close the second run");
    let recovered = load_in_mode(&client, &session, "default")
        .await
        .expect("after the late reply");
    assert_eq!(observed_mode(&recovered), Some("default"));
    assert_eq!(agent.mode_sets(), ["default", "default"]);
    client.shutdown().await;
}

async fn prompt_restored_session(client: &AgentSessionClient<NoInteraction>, session: &str) {
    let prompt = ProviderTurnInput::Prompt(session_event_model::ProviderSubmission::plain(vec![
        session_event_model::PromptContent::text("continue once".to_owned()).expect("prompt text"),
    ]));
    client
        .submit_with_approval_dispatch_for_input(
            session.to_owned(),
            session_event_model::InputId::generate(),
            prompt,
            (),
            None,
        )
        .await
        .expect("restored input completes");
}

#[derive(Default)]
struct RestoreObservations {
    events: std::sync::Mutex<Vec<session_event_model::SessionEvent>>,
    events_changed: tokio::sync::Notify,
}

impl acp_client_runtime::SessionEventSink for RestoreObservations {
    fn publish_skill_view(
        &self,
        _id: &str,
        _view: session_event_model::SkillView,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _id: &str) -> acp_client_runtime::HistoryReplayFuture<'_> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        Ok(())
    }

    fn publish(
        &self,
        _id: &str,
        event: session_event_model::SessionEvent,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        self.events
            .lock()
            .map_err(|_| acp_client_runtime::EventSinkClosed)?
            .push(event);
        self.events_changed.notify_waiters();
        Ok(())
    }
}

#[tokio::test]
async fn retired_restore_keeps_the_wire_reply_and_fences_its_replay_from_the_successor() {
    let clock = restore_clock();
    let observations = Arc::new(RestoreObservations::default());
    let (client, agent, session) = closed_session_with_sink(
        clock.clone(),
        Arc::new(crate::test_behavior::TestProviderBehavior),
        observations.clone(),
    )
    .await;

    agent.hold_next_restore_answer();
    let first = spawn_load(&client, &session, None);
    agent.received("session/load").await;
    let restore_wait = Duration::from_secs(30);
    clock
        .not_due_check_now(ClockInstant::ZERO.after(restore_wait))
        .await;
    agent
        .send_replay_chunk(&session, "retired attempt replay")
        .await;
    let _replayed = agent.request_permission(&session).await;
    clock
        .advance(restore_wait)
        .expect("expire the first attempt");
    assert!(matches!(
        first.await.expect("retired restore"),
        Err(ExternalProviderRuntimeError::RestoreNoAnswer)
    ));

    agent.replay_on_next_restore("untagged replay while both attempts are open");
    let successor = restore_without_mode(&client, &session, "session/load")
        .await
        .expect("the successor commits while the old reply is held");
    assert!(matches!(
        successor.disposition,
        RestoreDisposition::Restored {
            earlier_unanswered: true
        }
    ));
    assert_eq!(
        successor.replay_warning(RestoreVia::Load),
        Some("an earlier load timed out; replayed history may include its late events")
    );
    agent.release_load_answers();
    agent.held_load_answer_sent().await;
    let _settled = agent.request_permission(&session).await;
    prompt_restored_session(&client, &session).await;

    assert!(
        !agent
            .methods()
            .iter()
            .any(|method| method == "$/cancel_request"),
        "retiring the attempt must leave the SDK request correlated"
    );
    assert!(!observations.events.lock().expect("events").iter().any(|event| matches!(event,
        session_event_model::SessionEvent::ItemStarted { item } if item.text.as_deref() == Some("retired attempt replay")
    )), "the successor cannot publish the retired attempt's replay");
    assert!(observations.events.lock().expect("events").iter().any(|event| matches!(event,
        session_event_model::SessionEvent::ItemStarted { item } if item.text.as_deref() == Some("untagged replay while both attempts are open")
    )), "the current load must buffer the untagged update during overlap");
    assert_eq!(agent.prompt_sessions(), [session.as_str()]);
    client.shutdown().await;
}

#[tokio::test]
async fn an_unanswered_load_retires_its_queue_and_allows_a_same_session_retry() {
    for method in ["session/load", "session/resume"] {
        let clock = restore_clock();
        let observations = Arc::new(RestoreObservations::default());
        let (client, agent, session) = closed_session_with_sink(
            clock.clone(),
            Arc::new(crate::test_behavior::TestProviderBehavior),
            observations.clone(),
        )
        .await;
        let independent = client
            .create_session(PathBuf::from("/scenario"))
            .await
            .expect("independent session");
        agent.hold_next_restore_answer();
        clock
            .advance(Duration::from_millis(1))
            .expect("separate restore from the previous lifecycle deadlines");
        let mut first = Box::pin(restore_without_mode(&client, &session, method));
        let delay = Duration::from_secs(30);
        let deadline = clock.monotonic_now().after(delay);
        tokio::select! {
            () = async {
                agent.received(method).await;
                clock.not_due_check_now(deadline).await;
            } => {},
            result = &mut first => panic!("the unanswered restore ended before the deadline: {result:?}"),
        }
        agent
            .send_replay_chunk(&session, "expired restore replay sentinel")
            .await;
        agent.announce_replay_tool(&session, "expired-tool").await;
        let queued_id = session_event_model::InputId::generate();
        let queued_prompt = client.submit_with_approval_dispatch_for_input(
            session.clone(),
            queued_id.clone(),
            ProviderTurnInput::Prompt(session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("held for restore A".to_owned())
                    .expect("input"),
            ])),
            (),
            None,
        );
        tokio::pin!(queued_prompt);
        let queued = tokio::select! {
            waiting = client.wait_for_input(&session, &queued_id) => waiting.expect("input waits in A's owner"),
            ended = &mut queued_prompt => panic!("queued input settled during A: {ended:?}"),
        };
        prompt_restored_session(&client, &independent).await;
        assert_eq!(agent.prompt_sessions(), [independent.as_str()]);
        clock.advance(delay).expect("reach the restore deadline");
        let failure = first.await.expect_err("A never answered");
        assert!(
            matches!(failure, ExternalProviderRuntimeError::RestoreNoAnswer),
            "{failure:?}"
        );
        assert!(failure.to_string().contains("retry this session"));
        assert!(
            queued_prompt
                .await
                .expect_err("A's input is known unsent")
                .to_string()
                .contains("the restore did not activate")
        );

        let later = restore_without_mode(&client, &session, method)
            .await
            .expect("deliberate same-ID retry succeeds while A is silent");
        assert!(matches!(
            later.disposition,
            RestoreDisposition::Restored {
                earlier_unanswered: true
            }
        ));
        assert!(later.attempt.generation.number() > queued.generation.number());
        agent.hold_next_prompt();
        let retry_input = prompt_restored_session(&client, &session);
        tokio::pin!(retry_input);
        tokio::select! {
            () = agent.wait_for_held_prompt() => {},
            () = &mut retry_input => panic!("the retry input ended before the callback barrier"),
        }
        agent.send_stale_tool_callbacks("expired-tool").await;
        agent.release_held_prompt().await;
        retry_input.await;
        agent.release_load_answers();
        agent.held_load_answer_sent().await;
        let barrier = agent.request_permission(&session).await;
        assert_ne!(
            barrier
                .pointer("/error/code")
                .and_then(serde_json::Value::as_i64),
            Some(-32601)
        );
        assert_eq!(
            agent.prompt_sessions(),
            [independent.as_str(), session.as_str()]
        );
        assert!(!observations.events.lock().expect("events").iter().any(|event| matches!(event,
            session_event_model::SessionEvent::ItemStarted{ item } | session_event_model::SessionEvent::ItemUpdated{ item }
                if item.text.as_deref().is_some_and(|text| text.contains("expired restore todo sentinel") || text.contains("expired restore plan sentinel"))
        )), "the retry received a callback belonging to the expired load");
        assert!(!observations.events.lock().expect("events").iter().any(|event| matches!(event,
            session_event_model::SessionEvent::ItemStarted{ item } if item.text.as_deref() == Some("expired restore replay sentinel")
        )));
        client.shutdown().await;
    }
}

#[tokio::test]
async fn a_lost_session_nudges_a_new_session_without_starting_one() {
    for (code, sentence) in [
        (-32002, "start a new session with the same setup"),
        (-32041, "the provider refused to restore this session"),
        (
            -32603,
            "the provider failed while restoring this session, so retry it",
        ),
    ] {
        let (client, agent, session) = closed_session(
            restore_clock(),
            Arc::new(crate::test_behavior::TestProviderBehavior),
        )
        .await;
        agent.reject_next_restore(code);
        let failure = client
            .restore(
                session.clone(),
                PathBuf::from("/scenario"),
                SessionRestoreSetup::default(),
                RestoreVia::Resume,
            )
            .await
            .expect_err("the harness refused restore");
        assert!(failure.to_string().contains(sentence), "{failure:?}");
        let seen = agent.methods();
        assert_eq!(
            seen.iter()
                .filter(|method| *method == "session/new")
                .count(),
            1
        );
        assert!(agent.prompt_sessions().is_empty());
        let accepted = client
            .restore(
                session.clone(),
                PathBuf::from("/scenario"),
                SessionRestoreSetup::default(),
                RestoreVia::Resume,
            )
            .await
            .expect("a new deliberate attempt may succeed");
        assert!(matches!(
            accepted.disposition,
            RestoreDisposition::Restored {
                earlier_unanswered: false
            }
        ));
        prompt_restored_session(&client, &session).await;
        assert_eq!(agent.prompt_sessions(), [session.as_str()]);
        client.shutdown().await;
    }
}

async fn restore_without_mode(
    client: &AgentSessionClient<NoInteraction>,
    session: &str,
    method: &str,
) -> Result<RestoreResult, ExternalProviderRuntimeError> {
    let id = session.to_owned();
    let cwd = PathBuf::from("/scenario");
    let setup = SessionRestoreSetup::default();
    let via = if method == "session/resume" {
        RestoreVia::Resume
    } else {
        RestoreVia::Load
    };
    client.restore(id, cwd, setup, via).await
}

fn observed_mode(result: &RestoreResult) -> Option<&str> {
    match &result.observed.get(&ProviderSettingKind::Mode)?.value {
        ObservedSetting::Confirmed(value) => Some(value.0.as_str()),
        ObservedSetting::LastConfirmed(_) | ObservedSetting::Unknown => None,
    }
}

async fn restore_window_permission(
    agent: &ScriptedLineAgent,
    id: &str,
    session: &str,
    path: &Path,
) -> Value {
    agent
        .request_callback(
            id,
            "session/request_permission",
            json!({
                "sessionId": session,
                "toolCall": {
                    "toolCallId": id, "title":"In-folder edit", "kind":"edit",
                    "locations":[{"path":path}],
                },
                "options":[
                    {"optionId":"allow","name":"Allow","kind":"allow_once"},
                    {"optionId":"reject","name":"Reject","kind":"reject_once"},
                ],
            }),
        )
        .await
}

fn restore_item_order(observations: &RestoreObservations) -> Vec<String> {
    observations
        .events
        .lock()
        .expect("restore observations")
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ItemStarted { item } => Some(item.item_id.clone()),
            _ => None,
        })
        .collect()
}

async fn wait_for_restore_item(observations: &RestoreObservations, item_id: &str) {
    loop {
        let changed = observations.events_changed.notified();
        if restore_item_order(observations)
            .iter()
            .any(|seen| seen == item_id)
        {
            return;
        }
        changed.await;
    }
}

#[tokio::test]
async fn load_replay_live_events_and_requests_across_all_three_windows_never_grant_before_activate()
{
    let observations = Arc::new(RestoreObservations::default());
    let clock = restore_clock();
    let (client, agent, session) = closed_session_with_sink(
        clock,
        Arc::new(crate::test_behavior::ClaudeLikeAutoBehavior),
        observations.clone(),
    )
    .await;
    restore_without_mode(&client, &session, "session/resume")
        .await
        .expect("previous run");
    agent.announce_replay_tool(&session, "retired-tool").await;
    wait_for_restore_item(&observations, "retired-tool").await;
    client
        .close_session(session.clone())
        .await
        .expect("retire the earlier run");
    observations
        .events
        .lock()
        .expect("restore observations")
        .clear();

    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target_file = cwd.join("Cargo.toml");
    agent.restore_in_mode("plan");
    agent.hold_next_restore_answer();
    agent.hold_setting_answers();
    let loading = tokio::spawn({
        let client = client.clone();
        let session = session.clone();
        async move {
            client
                .restore(
                    session,
                    cwd.clone(),
                    SessionRestoreSetup {
                        requested_mode: Some("auto".to_owned()),
                        scratch_folder: Some(cwd),
                        work_roots: SessionWorkRoots {
                            router_auto: true,
                            ..SessionWorkRoots::default()
                        },
                    },
                    RestoreVia::Load,
                )
                .await
        }
    });
    agent.received("session/load").await;
    agent
        .announce_replay_tool(&session, "history-before-load-answer")
        .await;
    let before_reply =
        restore_window_permission(&agent, "before-load-reply", &session, &target_file).await;
    assert_eq!(
        before_reply.get("result"),
        Some(&json!({"outcome":{"outcome":"cancelled"}}))
    );
    assert!(restore_item_order(&observations).is_empty());
    assert_ne!(client.in_folder_router_auto_for_test(&session), Some(true));

    agent.release_load_answers();
    // The mode request proves the owner consumed the load reply and captured
    // replay. Holding its answer keeps the wire-ready run from activation.
    agent.mode_sets_received(1).await;
    assert_eq!(agent.mode_sets(), ["auto"]);
    agent
        .announce_replay_tool(&session, "live-before-activation")
        .await;
    let before_activate =
        restore_window_permission(&agent, "before-activate", &session, &target_file).await;
    assert_eq!(
        before_activate.get("result"),
        Some(&json!({"outcome":{"outcome":"cancelled"}}))
    );
    assert!(
        restore_item_order(&observations).is_empty(),
        "history and live events await activation"
    );
    assert_ne!(client.in_folder_router_auto_for_test(&session), Some(true));

    agent.release_setting_answers();
    let restored = loading
        .await
        .expect("load task")
        .expect("activation with accepted settings");
    assert_eq!(observed_mode(&restored), Some("auto"));
    assert_eq!(client.in_folder_router_auto_for_test(&session), Some(true));
    agent.hold_next_prompt();
    let prompt = prompt_restored_session(&client, &session);
    tokio::pin!(prompt);
    tokio::select! {
        () = agent.wait_for_held_prompt() => {},
        () = &mut prompt => panic!("the first live prompt completed before the permission witness"),
    }
    agent
        .update_tool(&session, "retired-tool", "retired run must not publish")
        .await;
    agent
        .announce_replay_tool(&session, "live-after-activation")
        .await;
    wait_for_restore_item(&observations, "live-after-activation").await;
    let after_activate =
        restore_window_permission(&agent, "after-activate", &session, &target_file).await;
    assert_eq!(
        after_activate.get("result"),
        Some(&json!({"outcome":{"outcome":"selected","optionId":"allow"}}))
    );
    agent.release_held_prompt().await;
    prompt.await;

    let item_order = restore_item_order(&observations);
    let scenario_tools = item_order
        .iter()
        .filter(|id| {
            [
                "history-before-load-answer",
                "live-before-activation",
                "live-after-activation",
                "retired-tool",
            ]
            .contains(&id.as_str())
        })
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        scenario_tools,
        [
            "history-before-load-answer",
            "live-before-activation",
            "live-after-activation"
        ]
    );
    assert!(
        observations
            .events
            .lock()
            .expect("restore observations")
            .iter()
            .all(|event| match event {
                SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                    item.item_id != "retired-tool"
                }
                SessionEvent::ItemCompleted { item_id } => item_id != "retired-tool",
                _ => true,
            }),
        "a tool event belonging to the retired run was forwarded"
    );
    client.shutdown().await;
}

#[tokio::test]
async fn bounded_live_event_port_overflow_during_load_never_blocks_controller() {
    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        connection_epoch: ConnectionEpoch(Uuid::now_v7()),
    };
    // Four slots give the stream two credits and preserve room for exact replies.
    let capacity = NonZeroUsize::new(4).expect("carrier capacity");
    let (task, handle) = SessionOwnerTask::new(address, restore_clock(), capacity, capacity);
    let retired = CancellationToken::new();
    let stop = CancellationToken::new();
    let (route_preparing, preparing) = oneshot::channel();
    let (restore_finished, restored) = oneshot::channel();
    let owner = task.run(
        RoutePreparationPorts {
            route_preparing: Some(route_preparing),
            restore_finished: Some(restore_finished),
        },
        stop.clone(),
    );
    tokio::pin!(owner);
    let attempt = LoadAttempt(Uuid::now_v7());
    let admitted = handle
        .try_submit(
            address,
            SessionOwnerCommand::Restore {
                attempt,
                via: RestoreVia::Load,
            },
        )
        .expect("restore enters the command port");
    assert_eq!(
        owner.as_mut().now_or_never(),
        None,
        "owner awaits route readiness"
    );
    let run = preparing
        .now_or_never()
        .expect("owner reached route preparation")
        .expect("route preparation receipt");
    admitted
        .now_or_never()
        .expect("owner responded to the restore command")
        .expect("restore command receipt")
        .expect("restore admitted");
    assert!(
        matches!(handle.snapshots().borrow().lifecycle, SessionLifecycle::Loading { generation, .. } if generation == run.generation)
    );

    let port = handle.completion_port();
    let observation = || OwnerEvent::Stream {
        run: run.generation,
        expected_turn: None,
        event: SessionEvent::CapabilitiesChanged {
            capabilities: Default::default(),
        },
    };
    for _ in 0..2 {
        assert_eq!(
            port.send_lifecycle_observation(address, observation(), &retired)
                .now_or_never(),
            Some(Ok(()))
        );
    }
    let overflow = port.send_lifecycle_observation(address, observation(), &retired);
    tokio::pin!(overflow);
    assert_eq!(
        overflow.as_mut().now_or_never(),
        None,
        "the actual stream credit is exhausted"
    );
    port.reserve(address)
        .expect("the saturated stream must leave room for route readiness")
        .send(OwnerEvent::Prepare(RestorePreparation::RouteReady(run)));

    assert_eq!(
        owner.as_mut().now_or_never(),
        None,
        "owner remains running after draining events"
    );
    let result = restored
        .now_or_never()
        .expect("load settles while a backed-up stream producer yields")
        .expect("restore caller receives the outcome");
    assert_eq!(result.attempt, run);
    assert!(matches!(
        result.disposition,
        RestoreDisposition::Restored { .. }
    ));
    assert!(
        matches!(handle.snapshots().borrow().lifecycle, SessionLifecycle::Live { generation } if generation == run.generation)
    );
    retired.cancel();
    assert_eq!(overflow.now_or_never(), Some(Err(EventRefusal::Retired)));
    stop.cancel();
    assert_eq!(owner.now_or_never(), Some(Ok(())));
}
