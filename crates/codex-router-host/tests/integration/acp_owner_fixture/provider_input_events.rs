//! Provider Input and Turn identity at the scripted ACP boundary.

#[path = "provider_input_events/cancelled_turn.rs"]
mod cancelled_turn;
#[path = "provider_input_events/submitted_prompt.rs"]
mod submitted_prompt;

use std::{path::PathBuf, sync::Arc, time::Duration};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget, RefusedApprovalOffer,
    SessionEventSink,
};
use session_event_model::{ApprovalRequest, InputId, SessionEvent};
use tokio_util::sync::CancellationToken;

#[expect(
    clippy::expect_used,
    reason = "A closed fixture sink cannot acknowledge activation."
)]
async fn wait_for_activation(events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>) {
    let mut settings = false;
    loop {
        match events.recv().await.expect("session activation event") {
            SessionEvent::SettingsChanged { .. } => settings = true,
            SessionEvent::StateChanged {
                state: session_event_model::SessionState::Idle,
            } => {
                assert!(settings, "settings precede the activation Idle");
                break;
            }
            _ => {}
        }
    }
}

const INJECTED_STEER_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-steering-agent.ts"
);

const STARTED_STEER_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-steering-agent.ts"
);

const STREAMED_ITEMS_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-streamed-items-agent.ts"
);

const PROMPT_REQUIRED_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-steering-agent.ts"
);

struct NoopInteractionPort;
impl InteractionPort for NoopInteractionPort {
    type Context = ();
    type OperationId = u64;

    fn operation_id(_context: &Self::Context) -> Self::OperationId {
        1
    }
    fn binding_retirement(_context: &Self::Context) -> CancellationToken {
        CancellationToken::new()
    }
    fn request_approval(
        &self,
        _context: Self::Context,
        _request: ApprovalRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        Box::pin(async { ApprovalPortOutcome::Cancelled })
    }
    fn request_question(
        &self,
        _context: Self::Context,
        _request: session_event_model::QuestionRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, session_event_model::QuestionResponse> {
        Box::pin(async { session_event_model::QuestionResponse::Cancelled })
    }
    fn record_refusal(
        &self,
        _context: Self::Context,
        _refusal: RefusedApprovalOffer,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async {})
    }
    fn cancel_all(
        &self,
        _context: Self::Context,
        _reason: &'static str,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct CaptureEventSink(tokio::sync::mpsc::UnboundedSender<SessionEvent>);
impl SessionEventSink for CaptureEventSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: session_event_model::SkillView,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _session_id: &str) -> HistoryReplayFuture<'_> {
        Box::pin(async { Ok(()) })
    }
    fn publish_typed_item(
        &self,
        _: &str,
        _: session_event_model::TypedItemFact,
    ) -> Result<(), EventSinkClosed> {
        Ok(())
    }

    fn publish(&self, _session_id: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.0.send(event).map_err(|_| EventSinkClosed)
    }
}

/// Oracle: E5 gives each Input its own identity; a steer injected into a
/// running Turn links to that Turn without starting another one.
#[tokio::test]
async fn prompt_and_injected_steer_publish_distinct_inputs_on_one_turn() {
    assert_injected_steer_receipt(
        vec![session_event_model::PromptContent::text("Second".into()).expect("text")],
        "Second",
    )
    .await;
}

#[tokio::test]
async fn mixed_media_and_image_only_steers_publish_one_receipt() {
    let image = serde_json::from_value(
        serde_json::json!({"type":"image","mimeType":"image/png","data":"AA=="}),
    )
    .expect("image");
    assert_injected_steer_receipt(
        vec![
            session_event_model::PromptContent::text("left".into()).expect("text"),
            image,
            session_event_model::PromptContent::text("right".into()).expect("text"),
        ],
        "leftright",
    )
    .await;
    let image = serde_json::from_value(
        serde_json::json!({"type":"image","mimeType":"image/png","data":"AA=="}),
    )
    .expect("image");
    assert_injected_steer_receipt(vec![image], "").await;
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "Fixture setup and contract assertions must fail loudly when a receipt is missing."
)]
async fn assert_injected_steer_receipt(
    content: Vec<session_event_model::PromptContent>,
    expected_text: &str,
) {
    let root = tempfile::tempdir().expect("fixture root");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![INJECTED_STEER_FIXTURE.to_owned(), "injected".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    wait_for_activation(&mut events).await;
    let prompt_input = InputId::new("prompt-input").expect("input ID");
    let steer_input = InputId::new("steer-input").expect("input ID");
    let prompt = client.submit_with_approval_dispatch_for_input(
        session_id.clone(),
        prompt_input.clone(),
        acp_client_runtime::ProviderTurnInput::Prompt(
            session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("First".to_owned()).expect("text prompt"),
            ]),
        ),
        (),
        None,
    );
    tokio::pin!(prompt);
    let turn_started = tokio::select! {
        event = tokio::time::timeout(Duration::from_secs(2), events.recv()) => event.expect("turn starts").expect("event"),
        result = &mut prompt => panic!("prompt settled before turn began: {result:?}"),
    };
    let SessionEvent::TurnStarted { turn_id, input_id } = turn_started else {
        panic!("expected TurnStarted, got {turn_started:?}");
    };
    assert_eq!(input_id, prompt_input);
    assert!(
        uuid::Uuid::parse_str(&turn_id)
            .expect("UUID turn ID")
            .get_version_num()
            == 7
    );
    assert_submitted_user_item(&mut events, "First").await;

    let steering = client
        .steer_contents_with_input(
            session_id.clone(),
            steer_input.clone(),
            session_event_model::ProviderSubmission::plain(content),
            provider_session_machines::session_owner::SteerOrigin::Auto,
        )
        .await
        .expect("steer accepted");
    assert!(matches!(
        steering,
        acp_client_runtime::ProviderSteeringOutcome::Injected { .. }
    ));
    let accepted = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("input accepted")
        .expect("event");
    assert_eq!(
        accepted,
        SessionEvent::InputAccepted {
            input_id: steer_input,
            turn_id: turn_id.clone()
        }
    );
    assert_submitted_user_item(&mut events, expected_text).await;
    prompt.await.expect("prompt ends");
    let ended = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("turn ends")
        .expect("event");
    assert!(
        matches!(ended, SessionEvent::TurnEnded { turn_id: ended_turn_id, .. } if ended_turn_id == turn_id)
    );
    client.shutdown().await;
}

/// T2 keeps the applied steer and both terminal observations separately correlated.
#[tokio::test]
async fn started_new_turn_uses_the_steer_input_id_and_ends_on_provider_idle() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("started-steer-wire.jsonl");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: node_test_fixture::node_executable().expect("Node"),
            arguments: vec![
                STARTED_STEER_FIXTURE.to_owned(),
                "started".to_owned(),
                receipt.display().to_string(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    wait_for_activation(&mut events).await;
    let first = held_foreground(&client, session_id.clone());
    tokio::pin!(first);
    expect_held_foreground(&mut events, &mut first).await;
    assert!(
        matches!(events.recv().await, Some(SessionEvent::ItemStarted { item }) if item.text.as_deref() == Some("old response"))
    );
    let input_id = InputId::new("new-turn-steer").expect("input ID");
    let steering = client
        .steer_contents_with_input(
            session_id,
            input_id.clone(),
            session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("Begin".to_owned()).expect("text steer"),
            ]),
            provider_session_machines::session_owner::SteerOrigin::Auto,
        )
        .await
        .expect("steer accepted");
    assert_eq!(
        steering,
        acp_client_runtime::ProviderSteeringOutcome::StartedNewTurn
    );
    let event = next_turn_start(&mut events).await;
    let SessionEvent::TurnStarted {
        turn_id,
        input_id: observed_input,
    } = event
    else {
        panic!("expected TurnStarted, got {event:?}");
    };
    assert_eq!(observed_input, input_id);
    assert_eq!(
        uuid::Uuid::parse_str(&turn_id)
            .expect("UUID turn ID")
            .get_version_num(),
        7
    );
    assert_submitted_user_item(&mut events, "Begin").await;
    assert_eq!(
        client
            .session_activity("fixture-session".to_owned())
            .expect("activity"),
        acp_client_runtime::ProviderSessionActivity::Running
    );
    crate::acp_owner_fixture::acp_wire_capture::release_fixture(&receipt, ".release-old")
        .expect("release old prompt's actual terminal");
    let original = first.await.expect("old prompt retains its response");
    assert_eq!(
        original.stop_reason,
        session_event_model::StopReason::MaxTokens
    );
    assert_eq!(original.output, "old response");
    assert!(
        matches!(events.recv().await, Some(SessionEvent::ItemStarted { item }) if item.text.as_deref() == Some("new response"))
    );
    assert!(matches!(events.recv().await, Some(SessionEvent::TurnEnded {
        turn_id: earlier,
        outcome: session_event_model::TurnOutcome::Ended { stop_reason: session_event_model::StopReason::MaxTokens, .. },
    }) if earlier != turn_id));
    assert_eq!(
        client
            .session_activity("fixture-session".to_owned())
            .expect("activity after old terminal"),
        acp_client_runtime::ProviderSessionActivity::Running
    );
    crate::acp_owner_fixture::acp_wire_capture::release_fixture(&receipt, ".release-idle")
        .expect("release provider idle notification");
    assert!(matches!(
        events.recv().await,
        Some(SessionEvent::ItemCompleted { .. })
    ));
    let ended = events
        .recv()
        .await
        .expect("the new turn's observed terminal event");
    assert_eq!(
        ended,
        SessionEvent::TurnEnded {
            turn_id,
            outcome: session_event_model::TurnOutcome::Ended {
                stop_reason: session_event_model::StopReason::Unknown("provider_idle".to_owned()),
                local_cause: None,
            },
        }
    );
    assert_eq!(
        client
            .session_activity("fixture-session".to_owned())
            .expect("activity"),
        acp_client_runtime::ProviderSessionActivity::Idle
    );
    client.shutdown().await;
    let wire = crate::acp_owner_fixture::acp_wire_capture::read_capture(&receipt);
    assert_eq!(
        crate::acp_owner_fixture::acp_wire_capture::frames_of(
            &wire,
            crate::acp_owner_fixture::acp_wire_capture::AgentSide::Received,
            "session/prompt"
        )
        .len(),
        1
    );
    assert_eq!(
        crate::acp_owner_fixture::acp_wire_capture::frames_of(
            &wire,
            crate::acp_owner_fixture::acp_wire_capture::AgentSide::Received,
            "_session/steering"
        )
        .len(),
        1
    );
}

#[tokio::test]
async fn prompt_required_preserves_steer_input_when_prompted_normally() {
    let root = tempfile::tempdir().expect("fixture root");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![PROMPT_REQUIRED_FIXTURE.to_owned(), "required".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    wait_for_activation(&mut events).await;
    let first = held_foreground(&client, session_id.clone());
    tokio::pin!(first);
    expect_held_foreground(&mut events, &mut first).await;
    let input_id = InputId::new("steer-then-prompt").expect("input ID");
    let steering = client
        .steer_contents_with_input(
            session_id.clone(),
            input_id.clone(),
            session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("Hello".to_owned()).expect("text steer"),
            ]),
            provider_session_machines::session_owner::SteerOrigin::Auto,
        )
        .await
        .expect("steer response");
    assert_eq!(
        steering,
        acp_client_runtime::ProviderSteeringOutcome::StartedNewTurn
    );
    first.await.expect("the foreground prompt settles");
    let started = next_turn_start(&mut events).await;
    let SessionEvent::TurnStarted {
        turn_id,
        input_id: observed_input,
    } = started
    else {
        panic!("expected TurnStarted, got {started:?}");
    };
    assert_eq!(observed_input, input_id);
    assert_submitted_user_item(&mut events, "Hello").await;
    assert!(
        matches!(events.recv().await, Some(SessionEvent::TurnEnded { turn_id: ended_id,
        outcome: session_event_model::TurnOutcome::Ended { stop_reason: session_event_model::StopReason::EndTurn, .. }
    }) if ended_id == turn_id)
    );
    client.shutdown().await;
}

#[expect(
    clippy::expect_used,
    reason = "The fixture's literal input ID and text must be valid."
)]
async fn held_foreground(
    client: &AgentSessionClient<NoopInteractionPort>,
    session: String,
) -> Result<
    acp_client_runtime::ExternalProviderPromptOutcome,
    acp_client_runtime::ExternalProviderRuntimeError,
> {
    client
        .submit_with_approval_dispatch_for_input(
            session,
            InputId::new("held-foreground").expect("fixture input ID"),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("First".to_owned())
                        .expect("fixture prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
}

async fn expect_held_foreground(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
    foreground: &mut (
             impl std::future::Future<
        Output = Result<
            acp_client_runtime::ExternalProviderPromptOutcome,
            acp_client_runtime::ExternalProviderRuntimeError,
        >,
    > + Unpin
         ),
) {
    let started = tokio::select! {
        result = foreground => panic!("foreground settled before steering: {result:?}"),
        event = next_turn_start(events) => event,
    };
    assert!(
        matches!(started, SessionEvent::TurnStarted { input_id, .. } if input_id.as_str() == "held-foreground")
    );
    assert_submitted_user_item(events, "First").await;
}

#[expect(
    clippy::expect_used,
    reason = "A closed fixture sink cannot acknowledge turn start."
)]
async fn next_turn_start(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
) -> SessionEvent {
    loop {
        let event = events.recv().await.expect("turn start event");
        if matches!(event, SessionEvent::TurnStarted { .. }) {
            return event;
        }
    }
}

include!("ordered_prompt_chunks_cases.rs");

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "This test assertion must fail when a submitted history item is missing or malformed."
)]
async fn assert_submitted_user_item(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>,
    text: &str,
) {
    let submitted = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("submitted item deadline")
        .expect("submitted item");
    let SessionEvent::ItemStarted { item } = submitted else {
        panic!("expected submitted UserMessage, got {submitted:?}");
    };
    assert_eq!(item.kind, session_event_model::SessionItemKind::UserMessage);
    assert_eq!(item.text.as_deref(), Some(text));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("submitted completion deadline")
            .expect("submitted completion"),
        SessionEvent::ItemCompleted {
            item_id: item.item_id
        }
    );
}

/// Real session owner (`CHANGE-2.md` §1): a steer starts a new turn that ends via `provider_idle`;
/// forwarding the owner's live events into `HelperTurnNotifier` produces one notice for that
/// steered turn worded `"finished its turn"` (never `"lost its turn: provider_idle"`).
#[tokio::test]
async fn steer_started_turn_ending_on_provider_idle_notifies_parent_with_finished_its_turn() {
    use collaboration_runtime::helper_turn_notifier::{
        HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
        HelperTurnNoticeWrite, HelperTurnNotifier, HelperTurnOutcome, NotifierFuture,
    };
    use workspace_ids::SessionRef as MessageSessionRef;

    struct RecordingNoticePorts {
        sent: std::sync::Mutex<Vec<HelperTurnNoticeWrite>>,
    }
    impl HelperTurnNoticePorts for RecordingNoticePorts {
        fn resolve_parent<'call>(
            &'call self,
            session_id: &'call str,
            _stopping: bool,
        ) -> NotifierFuture<'call, HelperParentResolution> {
            let helper = MessageSessionRef {
                machine_id: "019f0000-0000-7000-8000-000000000001"
                    .parse()
                    .expect("machine"),
                session_id: session_id.parse().expect("helper session"),
            };
            let parent = MessageSessionRef {
                machine_id: "019f0000-0000-7000-8000-000000000001"
                    .parse()
                    .expect("machine"),
                session_id: "lead-session".parse().expect("parent session"),
            };
            let observe_target = collaboration_protocol::SessionRef {
                endpoint: collaboration_protocol::EndpointRef {
                    service_id: "019f0000-0000-7000-8000-000000000099"
                        .to_owned()
                        .try_into()
                        .expect("service"),
                    endpoint_id: "claude-local".to_owned().try_into().expect("endpoint"),
                },
                session_id: session_id.to_owned().try_into().expect("target session"),
            };
            Box::pin(async move {
                HelperParentResolution::Resolved {
                    helper,
                    observe_target,
                    parent: HelperParentLookup::Session(parent),
                }
            })
        }
        fn helper_title<'call>(
            &'call self,
            _session_id: &'call str,
        ) -> NotifierFuture<'call, Option<String>> {
            Box::pin(async { None })
        }
        fn send_notice<'call>(
            &'call self,
            write: HelperTurnNoticeWrite,
            _stopping: bool,
        ) -> NotifierFuture<'call, Result<(), String>> {
            self.sent.lock().expect("sent lock").push(write);
            Box::pin(async { Ok(()) })
        }
    }

    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("started-steer-notifier.jsonl");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: node_test_fixture::node_executable().expect("Node"),
            arguments: vec![
                STARTED_STEER_FIXTURE.to_owned(),
                "started".to_owned(),
                receipt.display().to_string(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    wait_for_activation(&mut events).await;

    let ports = Arc::new(RecordingNoticePorts {
        sent: std::sync::Mutex::new(Vec::new()),
    });
    let (notifier, task) = HelperTurnNotifier::pair(ports.clone());
    let worker = tokio::spawn(task.run());

    let first = held_foreground(&client, session_id.clone());
    tokio::pin!(first);
    expect_held_foreground(&mut events, &mut first).await;
    let _ = events.recv().await;

    let steer_input = InputId::new("new-turn-steer-idle").expect("input ID");
    let steering = client
        .steer_contents_with_input(
            session_id.clone(),
            steer_input.clone(),
            session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("Begin".to_owned()).expect("text steer"),
            ]),
            provider_session_machines::session_owner::SteerOrigin::Auto,
        )
        .await
        .expect("steer accepted");
    assert_eq!(
        steering,
        acp_client_runtime::ProviderSteeringOutcome::StartedNewTurn
    );
    let SessionEvent::TurnStarted {
        turn_id: steered_turn_id,
        input_id: observed_input,
    } = next_turn_start(&mut events).await
    else {
        panic!("expected TurnStarted for steer");
    };
    assert_eq!(observed_input, steer_input);
    notifier.observe_fact(HelperTurnFact::TurnStarted {
        session_id: session_id.clone(),
        turn_id: steered_turn_id.clone(),
        input_id: Some(observed_input),
        started_at_ms: 1_763_380_800_000,
    });
    assert_submitted_user_item(&mut events, "Begin").await;

    crate::acp_owner_fixture::acp_wire_capture::release_fixture(&receipt, ".release-old")
        .expect("release old prompt terminal");
    let _ = first.await.expect("old prompt settles");
    crate::acp_owner_fixture::acp_wire_capture::release_fixture(&receipt, ".release-idle")
        .expect("release provider idle");

    let mut steered_ended = false;
    while !steered_ended {
        let Some(event) = events.recv().await else {
            panic!("event stream closed before steered turn ended");
        };
        if let SessionEvent::TurnEnded { turn_id, outcome } = event
            && turn_id == steered_turn_id
        {
            notifier.observe_fact(HelperTurnFact::TurnEnded {
                session_id: session_id.clone(),
                turn_id,
                outcome: HelperTurnOutcome::from(outcome),
                at_ms: 1_763_380_805_000,
            });
            steered_ended = true;
        }
    }

    notifier.stop_for_router_shutdown();
    worker.await.expect("notifier stops");
    client.shutdown().await;

    let sent = ports.sent.lock().expect("sent lock");
    assert_eq!(
        sent.len(),
        1,
        "expected exactly one notice for steered turn"
    );
    let expected_target = serde_json::to_string(&collaboration_protocol::SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: "019f0000-0000-7000-8000-000000000099"
                .to_owned()
                .try_into()
                .expect("service"),
            endpoint_id: "claude-local".to_owned().try_into().expect("endpoint"),
        },
        session_id: session_id.clone().try_into().expect("target session"),
    })
    .expect("target json");
    assert_eq!(
        sent[0].body.as_str(),
        format!(
            "Router notice: your helper finished its turn. \
             Read what it said with events_observe, target {expected_target} \
             (it also needs timeoutSeconds, maxEvents and maxBytes), or send it the next prompt."
        )
    );
}
