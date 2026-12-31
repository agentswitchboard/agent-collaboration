//! UW-25. Hold actual SDK responses while the owner's single clock advances.
use super::{AgentSessionClient, NoInteraction, ScriptedLineAgent, fixture_prompt};
use acp_client_runtime::{ExternalProviderRuntimeError, SessionRestoreSetup};
use acp_provider_adapters::AntigravityAcpBehavior;
use provider_session_machines::session_lifecycle_machine::RestoreVia;
use router_clock::{ClockInstant, ManualClock};
use std::{path::PathBuf, sync::Arc, time::Duration};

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

fn spawn_load(
    client: &Arc<AgentSessionClient<NoInteraction>>,
    session: &str,
) -> tokio::task::JoinHandle<Result<(), ExternalProviderRuntimeError>> {
    let client = Arc::clone(client);
    let session = session.to_owned();
    let setup = SessionRestoreSetup::default();
    tokio::spawn(async move {
        client
            .restore(session, PathBuf::from("/scenario"), setup, RestoreVia::Load)
            .await
            .map(|_admitted| ())
    })
}

struct Harness {
    clock: Arc<ManualClock>,
    agent: ScriptedLineAgent,
    client: Arc<AgentSessionClient<NoInteraction>>,
    history: Arc<RestoreObservations>,
    session: String,
    exhausted_message: Option<&'static str>,
}

impl Harness {
    async fn connect(behavior: Arc<dyn acp_client_runtime::ProviderBehavior>, warm: bool) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let history = Arc::new(RestoreObservations::default());
        let (local, peer) = tokio::io::duplex(65536);
        let (agent, task) = ScriptedLineAgent::start(peer);
        let exhausted_message = behavior
            .silent_restore_retry()
            .and_then(|retry| retry.exhausted_message);
        let client = Arc::new(
            AgentSessionClient::initialize_in_process(
                local,
                task,
                Arc::new(NoInteraction),
                history.clone(),
                behavior,
                clock.clone(),
            )
            .await
            .expect("connect"),
        );
        if warm {
            let other = client
                .create_session("/scenario".into())
                .await
                .expect("warm");
            client.close_session(other).await.expect("close");
        }
        Self {
            clock,
            agent,
            client,
            history,
            exhausted_message,
            session: "019f0000-0000-7000-8000-000000000369".to_owned(),
        }
    }
    fn texts(&self) -> Vec<String> {
        self.history
            .events
            .lock()
            .expect("history")
            .iter()
            .filter_map(|event| match event {
                session_event_model::SessionEvent::ItemStarted { item } => item.text.clone(),
                _ => None,
            })
            .collect()
    }
    async fn retry(&self) {
        self.agent.received_loads(1).await;
        self.clock
            .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(30)))
            .await;
        assert!(
            self.clock
                .has_not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(10))),
            "silent load has no ten-second retry"
        );
        self.advance(10);
        self.agent.received_loads(2).await;
    }
    fn advance(&self, seconds: u64) {
        self.clock
            .advance(Duration::from_secs(seconds))
            .expect("advance");
    }
    async fn messages(&self) {
        self.agent.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": self.session,
                "update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"M1"}}
            })
        ).await;
        self.agent.send_replay_chunk(&self.session, "M2").await;
    }
    async fn finish(&self, loads: usize) {
        let methods = self.agent.methods();
        assert_eq!(
            methods.iter().filter(|m| *m == "session/load").count(),
            loads
        );
        assert!(!methods.iter().any(|m| m == "$/cancel_request"));
        self.client.shutdown().await;
    }
}

#[tokio::test]
async fn cold_and_warm_silence_retry_once_and_fence_until_reply_or_prompt() {
    for warm in [false, true] {
        let rig = Harness::connect(Arc::new(AntigravityAcpBehavior), warm).await;
        rig.agent.hold_next_restore_answer();
        let load = spawn_load(&rig.client, &rig.session);
        rig.agent.received_loads(1).await;
        rig.agent.replay_on_next_restore("history");
        rig.retry().await;
        load.await.expect("task").expect("second load");
        rig.agent
            .send_replay_chunk(&rig.session, "late duplicate")
            .await;
        let _ordered = rig.agent.request_permission(&rig.session).await;
        if warm {
            rig.agent.release_load_answers();
            rig.agent.held_load_answer_sent().await;
            rig.agent
                .send_replay_chunk(&rig.session, "after reply")
                .await;
        }
        rig.agent.hold_next_prompt();
        let prompt = tokio::spawn({
            let client = rig.client.clone();
            let id = rig.session.clone();
            async move { fixture_prompt(&client, id).await }
        });
        rig.agent.wait_for_held_prompt().await;
        rig.agent
            .send_replay_chunk(&rig.session, "during prompt")
            .await;
        rig.agent.release_held_prompt().await;
        prompt.await.expect("task").expect("prompt");
        rig.agent
            .send_replay_chunk(&rig.session, "between turns")
            .await;
        loop {
            let changed = rig.history.events_changed.notified();
            if rig.texts().iter().any(|s| s == "between turns") {
                break;
            }
            changed.await;
        }
        let seen = rig.texts();
        assert_eq!(seen.iter().filter(|s| s.as_str() == "history").count(), 1);
        assert!(!seen.iter().any(|s| s == "late duplicate"), "{seen:?}");
        assert_eq!(seen.iter().any(|s| s == "after reply"), warm, "{seen:?}");
        assert!(seen.iter().any(|s| s == "during prompt"), "{seen:?}");
        rig.finish(2).await;
    }
}

#[tokio::test]
async fn earlier_success_splits_replay_but_an_error_keeps_the_only_copy() {
    for error in [false, true] {
        let rig = Harness::connect(Arc::new(AntigravityAcpBehavior), false).await;
        if error {
            rig.agent.reject_next_restore(-32603);
        }
        rig.agent.hold_next_restore_answer();
        rig.agent.hold_load_answers();
        let load = spawn_load(&rig.client, &rig.session);
        rig.retry().await;
        rig.messages().await;
        rig.agent.release_first_load();
        rig.agent.held_load_answer_sent().await;
        if !error {
            rig.messages().await;
        }
        rig.agent.release_load_answers();
        load.await.expect("task").expect("restore");
        assert_eq!(rig.texts(), ["M1", "M2"]);
        rig.finish(2).await;
    }
}

#[tokio::test]
async fn second_silence_expires_on_original_deadline() {
    let rig = Harness::connect(Arc::new(AntigravityAcpBehavior), false).await;
    rig.agent.hold_load_answers();
    let load = spawn_load(&rig.client, &rig.session);
    rig.retry().await;
    rig.advance(20);
    let failure = load
        .await
        .expect("task")
        .expect_err("both loads stayed silent");
    let message = failure.to_string();
    assert_eq!(message, rig.exhausted_message.expect("adapter guidance"));
    assert!(!message.contains("retry this session"));
    assert!(!message.contains("restart the Router"));
    rig.agent.release_load_answers();
    rig.finish(2).await;
}

#[tokio::test]
async fn ordinary_silence_keeps_the_generic_timeout() {
    let rig = Harness::connect(Arc::new(acp_provider_adapters::StandardAcpBehavior), false).await;
    rig.agent.hold_load_answers();
    let load = spawn_load(&rig.client, &rig.session);
    rig.agent.received_loads(1).await;
    rig.clock
        .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(30)))
        .await;
    rig.advance(30);
    let failure = load.await.expect("task").expect_err("load stayed silent");
    assert!(matches!(
        failure,
        ExternalProviderRuntimeError::RestoreNoAnswer
    ));
    assert_eq!(
        failure.to_string(),
        "the provider did not answer the restore in time, so retry this session"
    );
    rig.agent.release_load_answers();
    rig.finish(1).await;
}

#[tokio::test]
async fn slow_replay_and_non_opted_in_silence_wait_for_original_reply() {
    for replay in [false, true] {
        let behavior: Arc<dyn acp_client_runtime::ProviderBehavior> = if replay {
            Arc::new(AntigravityAcpBehavior)
        } else {
            Arc::new(acp_provider_adapters::CursorAcpBehavior)
        };
        let rig = Harness::connect(behavior, false).await;
        rig.agent.hold_next_restore_answer();
        let load = spawn_load(&rig.client, &rig.session);
        rig.agent.received_loads(1).await;
        if replay {
            rig.agent.send_replay_chunk(&rig.session, "progress").await;
        }
        let _barrier = rig.agent.request_permission(&rig.session).await;
        rig.advance(15);
        let _barrier = rig.agent.request_permission(&rig.session).await;
        rig.agent.release_load_answers();
        load.await.expect("task").expect("slow load");
        rig.finish(1).await;
    }
}

#[tokio::test]
async fn explicit_errors_end_the_load_without_retry() {
    for code in [-32002, -32603] {
        let rig = Harness::connect(Arc::new(AntigravityAcpBehavior), false).await;
        rig.agent.reject_next_restore(code);
        assert!(
            spawn_load(&rig.client, &rig.session)
                .await
                .expect("task")
                .is_err()
        );
        rig.advance(10);
        rig.finish(1).await;
    }
}
