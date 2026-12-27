#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use collaboration_contracts::{
    HubEvent, HubFuture, HubSessionSummary, SessionEventAttachment, SessionEventHubError,
    SkillViewAttachment,
};
use collaboration_runtime::turn_observation::TurnObservation;
use session_event_model::{InputId, SessionEvent, SessionState, TurnOutcome};

use crate::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
use collaboration_protocol::{
    ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderIdentity, ProviderRequestedPolicy, RouterAccess,
};
use collaboration_runtime::{
    NativeControlBackend, NativeScheduledPromptRunner, ScheduledPromptTierOutcome,
    UnmaterializedThreadHolder,
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_coordination_ports::schedule_tools::StartFailureReason as Reason;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;

async fn stored_session(
    prompt: &str,
) -> (
    tempfile::TempDir,
    Arc<ManualClock>,
    SessionRef,
    Arc<ExternalProviderSupervisor>,
    Arc<dyn SessionEventHub>,
    Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
) {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let mut identity = ExternalProviderSupervisor::schedule_fixture_binding();
    identity.capabilities = vec![ProviderCapability {
        name: ProviderCapabilityName::Load,
        status: ProviderCapabilityStatus::Supported,
        evidence: ProviderCapabilityEvidence::Advertised,
    }]
    .try_into()
    .unwrap();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: "stored-schedule-session".to_owned().try_into().unwrap(),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("provider.sqlite"))
        .await
        .unwrap();
    store
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: root.path().display().to_string().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        })
        .await
        .unwrap();

    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond(
            "init",
            json!({
                "protocolVersion":1,
                "agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}},
            }),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId":"stored-schedule-session"}),
        )
        .respond("load", json!({}))
        .expect_terminal_request(
            "prompt",
            "session/prompt",
            json!({
                "sessionId":"stored-schedule-session",
                "prompt":[{"type":"text","text":prompt}],
            }),
        )
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let store = Arc::new(tokio::sync::Mutex::new(store));
    let (supervisor, hub) = bind_scripted_provider(
        identity,
        script.launch(),
        store.clone(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    let joined = Arc::new(collaboration_service::JoinedSessionEventHub::new(
        hub,
        Arc::new(switchboard_session_store::SharedSessionStore::new(
            store.clone(),
        )),
    ));
    (root, clock, target, supervisor, joined, store)
}

fn start(
    due_at: chrono::DateTime<chrono::Utc>,
    run: &str,
    session: &str,
    instruction: &str,
) -> StartScheduleRun {
    StartScheduleRun {
        run_id: run.to_owned().try_into().unwrap(),
        schedule_id: "019f0000-0000-7000-8000-000000000602".parse().unwrap(),
        attempt: switchboard_coordination_ports::schedule_tools::StartAttempt::AT_MARK,
        due_at,
        machine_id: "019f0000-0000-7000-8000-000000000603".parse().unwrap(),
        session_id: session.parse().unwrap(),
        frozen_instruction: instruction.to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
        run_timeout_seconds: Default::default(),
        reply_budget_ms: None,
    }
}

struct UnexpectedFallback;

impl ScheduledPromptTier for UnexpectedFallback {
    fn try_execute<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        panic!("a managed error must never dispatch to a second provider")
    }
}

struct NoLivePeer;

impl LiveSessionOwnershipCheck for NoLivePeer {
    fn check<'call>(
        &'call self,
        _: &'call SessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'call, crate::LiveSessionOwnership> {
        Box::pin(std::future::ready(Ok(crate::LiveSessionOwnership::NotLive)))
    }
}

#[derive(Default)]
struct RecordedOutcomes {
    outcomes: std::sync::Mutex<Vec<ScheduleRunOutcome>>,
    submission_started: std::sync::atomic::AtomicBool,
}

impl RecordedOutcomes {
    fn submission_started(&self) -> bool {
        self.submission_started
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl ScheduleRunReporter for RecordedOutcomes {
    fn mark_submission_started(&self) {
        self.submission_started
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        self.outcomes.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn an_unloaded_record_is_loaded_before_the_frozen_prompt_and_reports_its_completion() {
    let (_root, clock, target, supervisor, hub, store) =
        stored_session("frozen scheduled text").await;
    assert_eq!(
        supervisor.owner_session_activity(&target),
        crate::ProviderSessionActivity::NotLoaded
    );
    let executor = schedule_execution_port(
        Some(managed_schedule_runner(
            supervisor.clone(),
            Arc::new(NoLivePeer),
            hub,
            store,
        )),
        UnexpectedFallback,
    );
    let outcomes = RecordedOutcomes::default();
    executor
        .execute(
            start(
                clock.utc_now(),
                "019f0000-0000-7000-8000-000000000601",
                "stored-schedule-session",
                "frozen scheduled text",
            ),
            &outcomes,
        )
        .await;
    assert!(
        outcomes.submission_started(),
        "successful prompt handoff must mark submission started"
    );
    assert_eq!(
        *outcomes.outcomes.lock().unwrap(),
        [
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: clock.utc_now()
            },
            ScheduleRunOutcome::TurnFinished {},
        ]
    );
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_pre_armed_schedule_refuses_a_durable_close_and_runs_after_reopen() {
    let (_root, clock, target, supervisor, hub, store) = stored_session("after reopen").await;
    let executor = schedule_execution_port(
        Some(managed_schedule_runner(
            supervisor.clone(),
            Arc::new(NoLivePeer),
            hub,
            store.clone(),
        )),
        UnexpectedFallback,
    );
    let now_ms = clock.utc_now().timestamp_millis();
    assert!(
        store
            .lock()
            .await
            .set_session_desired_state(
                &target,
                SessionDesiredState::Closed {
                    closed_at_ms: now_ms
                },
                now_ms
            )
            .await
            .unwrap()
    );
    let blocked = RecordedOutcomes::default();
    executor
        .execute(
            start(
                clock.utc_now(),
                "019f0000-0000-7000-8000-000000000621",
                "stored-schedule-session",
                "must never reach the harness",
            ),
            &blocked,
        )
        .await;
    assert!(!blocked.submission_started());
    assert_eq!(
        *blocked.outcomes.lock().unwrap(),
        [ScheduleRunOutcome::StartFailed {
            reason: Reason::SessionBlocked
        }]
    );
    assert_eq!(
        supervisor.owner_session_activity(&target),
        crate::ProviderSessionActivity::NotLoaded
    );

    assert!(
        store
            .lock()
            .await
            .set_session_desired_state(&target, SessionDesiredState::Open, now_ms)
            .await
            .unwrap()
    );
    let accepted = RecordedOutcomes::default();
    executor
        .execute(
            start(
                clock.utc_now(),
                "019f0000-0000-7000-8000-000000000622",
                "stored-schedule-session",
                "after reopen",
            ),
            &accepted,
        )
        .await;
    assert!(accepted.submission_started());
    assert_eq!(
        *accepted.outcomes.lock().unwrap(),
        [
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: clock.utc_now()
            },
            ScheduleRunOutcome::TurnFinished {},
        ]
    );
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_during_pre_handoff_submit_wait_never_marks_submission_started() {
    use tokio::sync::Notify;

    struct NotifyAfterAttachHub {
        inner: Arc<dyn SessionEventHub>,
        attached: Arc<Notify>,
        release_attach: Arc<Notify>,
        pause_once: std::sync::atomic::AtomicBool,
    }

    impl SessionEventHub for NotifyAfterAttachHub {
        fn attach(
            &self,
            session: message_board::SessionRef,
        ) -> HubFuture<'_, SessionEventAttachment> {
            Box::pin(async move {
                let attachment = self.inner.attach(session).await;
                if self
                    .pause_once
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    self.attached.notify_one();
                    self.release_attach.notified().await;
                }
                attachment
            })
        }

        fn skill_view(
            &self,
            session: message_board::SessionRef,
            path: std::path::PathBuf,
        ) -> HubFuture<'_, SkillViewAttachment> {
            self.inner.skill_view(session, path)
        }

        fn state(&self, session: message_board::SessionRef) -> HubFuture<'_, SessionState> {
            self.inner.state(session)
        }

        fn sessions(
            &self,
            endpoint: message_board::SessionEndpointRef,
        ) -> HubFuture<'_, Vec<HubSessionSummary>> {
            self.inner.sessions(endpoint)
        }
    }

    let (_root, clock, target, supervisor, hub, store) =
        stored_session("second uncontended prompt").await;
    let loaded = ensure_provider_session_loaded(
        &supervisor,
        &store,
        &NoLivePeer,
        &target,
        LoadPolicy::MayLoad,
    )
    .await;
    assert!(matches!(
        loaded,
        ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded
    ));

    let attached = Arc::new(Notify::new());
    let release_attach = Arc::new(Notify::new());
    let wrapped_hub: Arc<dyn SessionEventHub> = Arc::new(NotifyAfterAttachHub {
        inner: hub,
        attached: Arc::clone(&attached),
        release_attach: Arc::clone(&release_attach),
        pause_once: std::sync::atomic::AtomicBool::new(true),
    });
    let executor = schedule_execution_port(
        Some(managed_schedule_runner(
            supervisor.clone(),
            Arc::new(NoLivePeer),
            wrapped_hub,
            store,
        )),
        UnexpectedFallback,
    );

    let cancelled_outcomes = Arc::new(RecordedOutcomes::default());
    let task = tokio::spawn({
        let executor = Arc::clone(&executor);
        let outcomes = Arc::clone(&cancelled_outcomes);
        let due_at = clock.utc_now();
        async move {
            executor
                .execute(
                    start(
                        due_at,
                        "019f0000-0000-7000-8000-000000000611",
                        "stored-schedule-session",
                        "cancelled before handoff",
                    ),
                    outcomes.as_ref(),
                )
                .await;
        }
    });

    // Wait until hub.attach() finishes its own store read, then hold the
    // schedule store mutex before releasing prepare() so ProviderBackend::submit
    // blocks on its pre-handoff session_record read.
    attached.notified().await;
    let store_guard = supervisor.schedule_store().lock().await;
    release_attach.notify_one();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !cancelled_outcomes.submission_started(),
        "blocking inside pre-handoff submit setup must not mark submission started"
    );
    task.abort();
    let _ = task.await;
    drop(store_guard);
    assert!(!cancelled_outcomes.submission_started());
    assert!(cancelled_outcomes.outcomes.lock().unwrap().is_empty());

    let uncontended_outcomes = RecordedOutcomes::default();
    executor
        .execute(
            start(
                clock.utc_now(),
                "019f0000-0000-7000-8000-000000000612",
                "stored-schedule-session",
                "second uncontended prompt",
            ),
            &uncontended_outcomes,
        )
        .await;
    assert!(
        uncontended_outcomes.submission_started(),
        "uncontended submission handoff must mark submission started"
    );
    assert_eq!(
        *uncontended_outcomes.outcomes.lock().unwrap(),
        [
            ScheduleRunOutcome::TurnAccepted {
                accepted_at: clock.utc_now()
            },
            ScheduleRunOutcome::TurnFinished {},
        ]
    );
    supervisor.shutdown().await.unwrap();
}

struct ReplayHub(std::sync::Mutex<Option<SessionEventAttachment>>);

impl SessionEventHub for ReplayHub {
    fn attach(&self, _: message_board::SessionRef) -> HubFuture<'_, SessionEventAttachment> {
        let attachment = self
            .0
            .lock()
            .unwrap()
            .take()
            .ok_or(SessionEventHubError::Unavailable);
        Box::pin(std::future::ready(attachment))
    }

    fn skill_view(
        &self,
        _: message_board::SessionRef,
        _: std::path::PathBuf,
    ) -> HubFuture<'_, SkillViewAttachment> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }

    fn state(&self, _: message_board::SessionRef) -> HubFuture<'_, SessionState> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }

    fn sessions(
        &self,
        _: message_board::SessionEndpointRef,
    ) -> HubFuture<'_, Vec<HubSessionSummary>> {
        Box::pin(std::future::ready(Err(SessionEventHubError::Unavailable)))
    }
}

#[tokio::test]
async fn a_lagged_subscriber_replays_the_exact_start_and_end_in_order() {
    let target = SessionRef {
        endpoint: ExternalProviderSupervisor::schedule_fixture_binding().endpoint,
        session_id: "stored-schedule-session".to_owned().try_into().unwrap(),
    };
    let message_board::Identity::Session { session } = ProviderIdentity::Session(target)
        .to_board_identity()
        .unwrap()
    else {
        panic!("a provider session maps to a board session");
    };
    let start = HubEvent {
        sequence: 1,
        event: SessionEvent::TurnStarted {
            turn_id: "scheduled".to_owned(),
            input_id: InputId::new("fixture-input".to_owned()).unwrap(),
        },
    };
    let end = HubEvent {
        sequence: 2,
        event: SessionEvent::TurnEnded {
            turn_id: "scheduled".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: session_event_model::StopReason::EndTurn,
                local_cause: None,
            },
        },
    };
    let (socket, receiver) = tokio::sync::broadcast::channel(1);
    socket.send(start.clone()).unwrap();
    socket.send(end.clone()).unwrap();
    let (_, next_receiver) = tokio::sync::broadcast::channel(1);
    let hub = ReplayHub(std::sync::Mutex::new(Some(SessionEventAttachment {
        snapshot: vec![start.clone(), end.clone()],
        receiver: next_receiver,
        epoch: 3,
        latest_issued_sequence: 2,
    })));
    let mut events = TurnObservation::new(
        &hub,
        session,
        SessionEventAttachment {
            snapshot: vec![],
            receiver,
            epoch: 3,
            latest_issued_sequence: 0,
        },
    );
    assert_eq!(
        events
            .started(&InputId::new("fixture-input".to_owned()).unwrap())
            .await
            .as_deref(),
        Some("scheduled")
    );
    assert!(matches!(
        events.ended("scheduled").await,
        Some(TurnOutcome::Ended { .. })
    ));
}

#[derive(Clone, Copy)]
enum Ownership {
    Absent,
    Busy,
    Gone,
    Ambiguous,
    ReadFailure,
}

struct CandidateStore(Ownership);

impl ScheduledSessionBackend for CandidateStore {
    fn saved_state<'call>(
        &'call self,
        _: &'call str,
    ) -> BoxFuture<'call, Result<Option<SessionDesiredState>, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn candidates(&self, id: &SessionId) -> Vec<SessionRef> {
        let candidate = |name: &str| {
            let mut endpoint = ExternalProviderSupervisor::schedule_fixture_binding().endpoint;
            endpoint.endpoint_id = name.to_owned().try_into().unwrap();
            SessionRef {
                endpoint,
                session_id: id.clone(),
            }
        };
        let mut targets = vec![candidate("claude-local")];
        if matches!(self.0, Ownership::Ambiguous) {
            targets.push(candidate("cursor-local"));
        }
        targets
    }
    fn snapshot(&self, _: &SessionRef) -> Option<SessionSnapshot> {
        None
    }
    fn recorded<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<bool, ScheduledSessionReadFailed>> {
        Box::pin(std::future::ready(match self.0 {
            Ownership::ReadFailure => Err(ScheduledSessionReadFailed),
            Ownership::Absent => Ok(false),
            Ownership::Busy | Ownership::Gone | Ownership::Ambiguous => Ok(true),
        }))
    }
    fn load<'a>(&'a self, _: &'a SessionRef) -> BoxFuture<'a, ScheduledLoad> {
        Box::pin(std::future::ready(match self.0 {
            Ownership::Busy => ScheduledLoad::Busy,
            Ownership::Gone => ScheduledLoad::SessionNotFound,
            Ownership::Absent | Ownership::ReadFailure | Ownership::Ambiguous => {
                panic!("no unique owner")
            }
        }))
    }
    fn submit<'a>(
        &'a self,
        _: &'a SessionRef,
        _: ScheduledPrompt,
        _: &'a (dyn Fn() + Send + Sync),
    ) -> BoxFuture<'a, ScheduledSubmission> {
        panic!("no ready target")
    }
}

fn managed(owner: Ownership, clock: Arc<ManualClock>) -> ScheduledPromptRunner {
    ScheduledPromptRunner::new(
        Arc::new(CandidateStore(owner)),
        Arc::new(ReplayHub(std::sync::Mutex::new(None))),
        clock,
    )
}

const THREAD: &str = "01960000-0000-7000-8000-000000000001";

async fn assert_refusal(
    port: Arc<dyn ScheduleRunExecutionPort>,
    clock: &ManualClock,
    reason: Reason,
) {
    let outcomes = RecordedOutcomes::default();
    port.execute(
        start(
            clock.utc_now(),
            "01960000-0000-7000-8000-000000000002",
            THREAD,
            "frozen",
        ),
        &outcomes,
    )
    .await;
    assert!(!outcomes.submission_started());
    assert_eq!(
        *outcomes.outcomes.lock().unwrap(),
        [ScheduleRunOutcome::StartFailed { reason }]
    );
}

#[tokio::test]
async fn managed_refusals_are_final_even_for_native_shaped_ids() {
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    for (owner, reason) in [
        (Ownership::Busy, Reason::SessionBusy),
        (Ownership::Gone, Reason::SessionGone),
        (Ownership::Ambiguous, Reason::SessionGone),
        (Ownership::ReadFailure, Reason::SessionBusy),
    ] {
        let port = schedule_execution_port(Some(managed(owner, clock.clone())), UnexpectedFallback);
        assert_refusal(port, &clock, reason).await;
    }
}

#[tokio::test]
async fn absent_managed_owner_or_supervisor_reaches_native_admission() {
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let backend = NativeControlBackend {
        account: None,
        endpoint: serde_json::from_value(
            json!({"serviceId":"01960000-0000-7000-8000-000000000003","endpointId":"codex-local"}),
        )
        .unwrap(),
        gate: Default::default(),
        codex_home: Default::default(),
    };
    // Only native admission can produce Busy here. Exhausted tiers would report Gone.
    for owner in [None, Some(managed(Ownership::Absent, clock.clone()))] {
        let native = NativeScheduledPromptRunner::new(
            backend.clone(),
            Arc::new(UnmaterializedThreadHolder::new()),
            clock.clone(),
        );
        assert_refusal(
            schedule_execution_port(owner, native),
            &clock,
            Reason::SessionBusy,
        )
        .await;
    }
}
