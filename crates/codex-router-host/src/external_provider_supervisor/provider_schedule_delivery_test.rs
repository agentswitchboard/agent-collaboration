#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;

#[test]
fn missing_and_unsupported_records_are_distinct_from_temporarily_unavailable_loads() {
    assert_eq!(load_result(ProviderSessionLoadOutcome::Ready), Ok(()));
    for gone in [
        ProviderSessionLoadOutcome::MissingRecord,
        ProviderSessionLoadOutcome::UnsupportedLoad,
    ] {
        assert_eq!(load_result(gone), Err(StartFailureReason::SessionGone));
    }
    assert_eq!(
        load_result(ProviderSessionLoadOutcome::LiveElsewhere),
        Err(StartFailureReason::SessionBusy)
    );
}

#[test]
fn completion_belongs_to_the_exact_turn() {
    let event = SessionEvent::TurnEnded {
        turn_id: "scheduled".to_owned(),
        outcome: TurnOutcome::Ended {
            stop_reason: session_event_model::StopReason::EndTurn,
            local_cause: None,
        },
    };
    assert_eq!(terminal_event(&event, "another turn"), None);
    assert!(matches!(
        terminal_event(&event, "scheduled"),
        Some(TurnOutcome::Ended { .. })
    ));
}

struct NoLivePeer;

impl LiveSessionOwnershipCheck for NoLivePeer {
    fn check<'call>(
        &'call self,
        _: &'call ProviderSessionRef,
    ) -> collaboration_contracts::DeliveryFuture<'call, crate::LiveSessionOwnership> {
        Box::pin(std::future::ready(Ok(crate::LiveSessionOwnership::NotLive)))
    }
}

#[derive(Default)]
struct RecordedOutcomes(std::sync::Mutex<Vec<ScheduleRunOutcome>>);

impl ScheduleRunReporter for RecordedOutcomes {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        self.0.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn an_unloaded_record_is_loaded_before_the_frozen_prompt_and_reports_its_completion() {
    use crate::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
    use collaboration_protocol::{
        ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
        ProviderCapabilityStatus, ProviderRequestedPolicy, RouterAccess,
    };
    use router_clock::{ManualClock, RuntimeClock};
    use serde_json::json;
    use switchboard_session_store::{ProviderOperationStore, ProviderSessionRecord};

    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
    let mut identity = crate::external_provider_supervisor::tests::binding();
    identity.capabilities = vec![ProviderCapability {
        name: ProviderCapabilityName::Load,
        status: ProviderCapabilityStatus::Supported,
        evidence: ProviderCapabilityEvidence::Advertised,
    }]
    .try_into()
    .unwrap();
    let target = ProviderSessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: "stored-schedule-session".to_owned().try_into().unwrap(),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("provider.sqlite"))
        .await
        .unwrap();
    store
        .record_session(&ProviderSessionRecord {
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
                "prompt":[{"type":"text","text":"frozen scheduled text"}],
            }),
        )
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let (supervisor, hub) = bind_scripted_provider(
        identity,
        script.launch(),
        Arc::new(tokio::sync::Mutex::new(store)),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    assert_eq!(
        supervisor.owner_session_activity(&target),
        crate::ProviderSessionActivity::NotLoaded
    );
    let executor = supervisor.schedule_execution_port(Arc::new(NoLivePeer), hub);
    let outcomes = RecordedOutcomes::default();
    executor
        .execute(
            StartScheduleRun {
                run_id: "019f0000-0000-7000-8000-000000000601"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                schedule_id: "019f0000-0000-7000-8000-000000000602".parse().unwrap(),
                attempt: switchboard_coordination_ports::schedule_tools::StartAttempt::AT_MARK,
                due_at: clock.utc_now(),
                machine_id: "019f0000-0000-7000-8000-000000000603".parse().unwrap(),
                session_id: "stored-schedule-session".parse().unwrap(),
                frozen_instruction: "frozen scheduled text".to_owned().try_into().unwrap(),
                open_if_unloaded: Default::default(),
            },
            &outcomes,
        )
        .await;
    assert_eq!(
        *outcomes.0.lock().unwrap(),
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
    fn attach(
        &self,
        _: message_board::SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, SessionEventAttachment> {
        let attachment = self
            .0
            .lock()
            .unwrap()
            .take()
            .ok_or(collaboration_contracts::SessionEventHubError::Unavailable);
        Box::pin(std::future::ready(attachment))
    }

    fn skill_view(
        &self,
        _: message_board::SessionRef,
        _: std::path::PathBuf,
    ) -> collaboration_contracts::HubFuture<'_, collaboration_contracts::SkillViewAttachment> {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }

    fn state(
        &self,
        _: message_board::SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, SessionState> {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }

    fn sessions(
        &self,
        _: message_board::SessionEndpointRef,
    ) -> collaboration_contracts::HubFuture<'_, Vec<collaboration_contracts::HubSessionSummary>>
    {
        Box::pin(std::future::ready(Err(
            collaboration_contracts::SessionEventHubError::Unavailable,
        )))
    }
}

#[tokio::test]
async fn a_lagged_subscriber_replays_the_exact_start_and_end_in_order() {
    let target = ProviderSessionRef {
        endpoint: crate::external_provider_supervisor::tests::binding().endpoint,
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
    let mut events = TurnEvents::new(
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
            .next(|event| matches!(event, SessionEvent::TurnStarted { .. }).then(|| event.clone()))
            .await,
        Some(start.event)
    );
    assert_eq!(
        events
            .next(|event| terminal_event(event, "scheduled"))
            .await,
        terminal_event(&end.event, "scheduled")
    );
}
