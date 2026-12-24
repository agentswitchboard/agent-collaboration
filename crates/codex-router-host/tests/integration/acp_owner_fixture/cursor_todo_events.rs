//! Cursor's connection requests must retain their originating Session.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget, RefusedApprovalOffer,
    SessionEventSink,
};
use session_event_model::{ApprovalRequest, SessionEvent, SessionItemKind};
use tokio_util::sync::CancellationToken;

const TWO_SESSION_TODOS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/cursor-todos-agent.ts"
);

const SINGLE_RUNNING_TODO: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/cursor-todos-agent.ts"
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

#[derive(Default)]
struct CaptureEventSink(Mutex<Vec<(String, SessionEvent)>>);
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

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    #[expect(
        clippy::unwrap_in_result,
        reason = "This test double must fail on broken fixture invariants instead of reporting a product error."
    )]
    fn publish(&self, session_id: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.0
            .lock()
            .expect("event sink")
            .push((session_id.to_owned(), event));
        Ok(())
    }
}

/// Oracle: Cursor omits sessionId in update_todos; observed tool calls on
/// concurrent Sessions must keep each plan Item in its own Session history.
#[tokio::test]
async fn concurrent_cursor_todos_publish_to_their_observed_sessions() {
    let root = tempfile::tempdir().expect("fixture root");
    let sink = Arc::new(CaptureEventSink::default());
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![TWO_SESSION_TODOS.to_owned(), "two".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let first = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("first session");
    let second = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("second session");
    let (first_result, second_result) =
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(
                client.submit_with_approval_dispatch_for_input(
                    first.clone(),
                    session_event_model::InputId::generate(),
                    acp_client_runtime::ProviderTurnInput::Prompt(
                        session_event_model::ProviderSubmission::plain(vec![
                            session_event_model::PromptContent::text("One".to_owned())
                                .expect("text prompt")
                        ])
                    ),
                    (),
                    None
                ),
                client.submit_with_approval_dispatch_for_input(
                    second.clone(),
                    session_event_model::InputId::generate(),
                    acp_client_runtime::ProviderTurnInput::Prompt(
                        session_event_model::ProviderSubmission::plain(vec![
                            session_event_model::PromptContent::text("Two".to_owned())
                                .expect("text prompt")
                        ])
                    ),
                    (),
                    None
                )
            )
        })
        .await
        .expect("fixture exchanges complete");
    first_result.expect("first prompt");
    second_result.expect("second prompt");
    client.shutdown().await;
    let events = sink.0.lock().expect("event sink");
    for (session_id, expected_text) in [
        (first.as_str(), "First task"),
        (second.as_str(), "Second task"),
    ] {
        assert!(
            events.iter().any(|(owner, event)| owner == session_id
                && matches!(event, SessionEvent::ItemStarted { item }
                if item.kind == SessionItemKind::Plan
                    && item.text.as_deref().is_some_and(|text| text.contains(expected_text)))),
            "plan Item for {session_id}: {events:?}"
        );
        assert!(
            events.iter().any(|(owner, event)| owner == session_id
                && matches!(event, SessionEvent::ItemUpdated { item }
                    if item.kind == SessionItemKind::Plan
                        && item.text.as_deref().is_some_and(|text| text.contains(&format!("Plan for {session_id}"))))),
            "updated plan for {session_id}: {events:?}"
        );
    }
    assert_eq!(events.iter().filter(|(_, event)| matches!(event, SessionEvent::ItemStarted { item } if item.kind == SessionItemKind::Plan)).count(), 2);
}

/// Without a tool card, one running Turn is a unique Session owner.
#[tokio::test]
async fn a_single_running_turn_routes_an_unobserved_cursor_todo() {
    let root = tempfile::tempdir().expect("fixture root");
    let sink = Arc::new(CaptureEventSink::default());
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![SINGLE_RUNNING_TODO.to_owned(), "single".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.submit_with_approval_dispatch_for_input(
            session_id.clone(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Go".to_owned()).expect("text prompt"),
                ]),
            ),
            (),
            None,
        ),
    )
    .await
    .expect("exchange completes")
    .expect("prompt ends");
    client.shutdown().await;
    assert!(
        sink.0
            .lock()
            .expect("event sink")
            .iter()
            .any(|(owner, event)| owner == &session_id
                && matches!(event, SessionEvent::ItemStarted { item }
            if item.kind == SessionItemKind::Plan
                && item.text.as_deref().is_some_and(|text| text.contains("Fallback task"))))
    );
}

/// Sends one plain prompt on `session_id` and waits for its turn to end.
#[expect(
    clippy::expect_used,
    reason = "A prompt the fixture cannot run must fail its test at once."
)]
async fn prompt_turn(client: &AgentSessionClient<NoopInteractionPort>, session_id: &str) {
    client
        .submit_with_approval_dispatch_for_input(
            session_id.to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Go".to_owned()).expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt ends");
}

/// Oracle: review F4 and the Lead's ruling (option b): a todo update that
/// names a tool call announced in an ended turn is dropped, never attributed
/// to the turn running now, even after a late tool_call_update names it.
#[tokio::test]
async fn a_late_cursor_todo_for_an_ended_turns_tool_call_is_dropped() {
    // Arrange
    let root = tempfile::tempdir().expect("fixture root");
    let sink = Arc::new(CaptureEventSink::default());
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![SINGLE_RUNNING_TODO.to_owned(), "late".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");

    // Act: turn one announces the tool call; turn two gets its late update.
    prompt_turn(&client, &session_id).await;
    prompt_turn(&client, &session_id).await;
    client.shutdown().await;

    // Assert
    let events = sink.0.lock().expect("event sink");
    let attributed = events.iter().any(|(_, event)| {
        matches!(event, SessionEvent::ItemStarted { item }
                if item.text.as_deref().is_some_and(|text| text.contains("Late task")))
    });
    assert!(
        !attributed,
        "the ended turn's todo update was attributed to the running turn"
    );
    let first_call_starts = events.iter().filter(|(_, event)| {
        matches!(event, SessionEvent::ItemStarted { item } if item.item_id == "early-tool")
    }).count();
    assert_eq!(
        first_call_starts, 1,
        "the late continuation cannot start another tool item"
    );
}
