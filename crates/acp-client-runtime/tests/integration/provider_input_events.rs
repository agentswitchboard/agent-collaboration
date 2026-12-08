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
            executable: PathBuf::from("node"),
            arguments: vec![INJECTED_STEER_FIXTURE.to_owned(), "injected".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(crate::test_behavior::TestProviderBehavior),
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
            executable: PathBuf::from("node"),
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
        std::sync::Arc::new(crate::test_behavior::TestProviderBehavior),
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
    crate::acp_wire_capture::release_fixture(&receipt, ".release-old")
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
    crate::acp_wire_capture::release_fixture(&receipt, ".release-idle")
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
    let wire = crate::acp_wire_capture::read_capture(&receipt);
    assert_eq!(
        crate::acp_wire_capture::frames_of(
            &wire,
            crate::acp_wire_capture::AgentSide::Received,
            "session/prompt"
        )
        .len(),
        1
    );
    assert_eq!(
        crate::acp_wire_capture::frames_of(
            &wire,
            crate::acp_wire_capture::AgentSide::Received,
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
            executable: PathBuf::from("node"),
            arguments: vec![PROMPT_REQUIRED_FIXTURE.to_owned(), "required".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(crate::test_behavior::TestProviderBehavior),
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

/// Oracle: R24 presents the same ordered text Items to every subscriber;
/// streaming chunks update one Item before a different kind starts.
#[tokio::test]
async fn text_and_thought_chunks_publish_ordered_items() {
    let root = tempfile::tempdir().expect("fixture root");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            executable: PathBuf::from("node"),
            arguments: vec![STREAMED_ITEMS_FIXTURE.to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(crate::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    let outcome = client
        .submit_with_approval_dispatch_for_input(
            session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Begin".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt ends");
    assert_eq!(outcome.output, "Hello world");
    client.shutdown().await;
    let mut observed = Vec::new();
    while let Ok(event) = events.try_recv() {
        observed.push(event);
    }
    let mut items = observed.iter().filter(|event| {
        matches!(
            event,
            SessionEvent::ItemStarted { .. }
                | SessionEvent::ItemUpdated { .. }
                | SessionEvent::ItemCompleted { .. }
        )
    });
    let Some(SessionEvent::ItemStarted { item: submitted }) = items.next() else {
        panic!("submitted user message not started: {observed:?}")
    };
    assert_eq!(
        submitted.kind,
        session_event_model::SessionItemKind::UserMessage
    );
    assert_eq!(submitted.text.as_deref(), Some("Begin"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: submitted.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: message }) = items.next() else {
        panic!("agent message not started: {observed:?}")
    };
    assert_eq!(
        message.kind,
        session_event_model::SessionItemKind::AgentMessage
    );
    assert_eq!(message.text.as_deref(), Some("Hello"));
    let Some(SessionEvent::ItemUpdated { item: updated }) = items.next() else {
        panic!("agent message not updated: {observed:?}")
    };
    assert_eq!(updated.item_id, message.item_id);
    assert_eq!(updated.text.as_deref(), Some("Hello world"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: message.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: thought }) = items.next() else {
        panic!("thought not started: {observed:?}")
    };
    assert_eq!(
        thought.kind,
        session_event_model::SessionItemKind::AgentThought
    );
    assert_eq!(thought.text.as_deref(), Some("Thinking"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: thought.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: tool }) = items.next() else {
        panic!("tool not started: {observed:?}")
    };
    assert_eq!(tool.item_id, "tool-one");
    assert!(matches!(
        &tool.kind,
        session_event_model::SessionItemKind::ToolCall {
            status: session_event_model::ToolCallStatus::Pending,
            ..
        }
    ));
    let Some(SessionEvent::ItemUpdated { item: updated_tool }) = items.next() else {
        panic!("tool not updated: {observed:?}")
    };
    assert_eq!(updated_tool.item_id, tool.item_id);
    assert!(matches!(
        &updated_tool.kind,
        session_event_model::SessionItemKind::ToolCall {
            status: session_event_model::ToolCallStatus::Completed,
            ..
        }
    ));
    let Some(SessionEvent::ItemStarted { item: plan }) = items.next() else {
        panic!("plan not started: {observed:?}")
    };
    assert_eq!(plan.kind, session_event_model::SessionItemKind::Plan);
    assert!(
        plan.text
            .as_deref()
            .is_some_and(|text| text.contains("Build client"))
    );
    let Some(SessionEvent::ItemStarted { item: unknown }) = items.next() else {
        panic!("unknown update not recorded: {observed:?}")
    };
    assert_eq!(
        unknown.kind,
        session_event_model::SessionItemKind::Unknown {
            source_kind: "future_kind".to_owned()
        }
    );
    assert_eq!(unknown.text.as_deref(), Some("Future detail"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: unknown.item_id.clone()
        })
    );
    for expected_kind in [
        session_event_model::SessionItemKind::ModeChange,
        session_event_model::SessionItemKind::ConfigChange,
        session_event_model::SessionItemKind::SessionInfo,
        session_event_model::SessionItemKind::Usage,
        session_event_model::SessionItemKind::Notice,
    ] {
        let Some(SessionEvent::ItemStarted { item }) = items.next() else {
            panic!("metadata Item absent: {observed:?}")
        };
        assert_eq!(item.kind, expected_kind);
        assert_eq!(
            items.next(),
            Some(&SessionEvent::ItemCompleted {
                item_id: item.item_id.clone()
            })
        );
    }
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: tool.item_id.clone()
        })
    );
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: plan.item_id.clone()
        })
    );
    assert!(matches!(
        observed.iter().rev().nth(1),
        Some(SessionEvent::TurnEnded { .. })
    ));
    assert!(matches!(
        observed.last(),
        Some(SessionEvent::StateChanged {
            state: session_event_model::SessionState::Unloaded
        })
    ));
}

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
