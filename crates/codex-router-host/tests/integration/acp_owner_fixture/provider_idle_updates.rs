//! Session updates keep their identity and settings outside an active prompt.

use std::{path::PathBuf, sync::Arc};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget, RefusedApprovalOffer,
    SessionEventSink,
};
use session_event_model::{ApprovalRequest, SessionEvent, SessionItemKind, ToolCallStatus};
use tokio_util::sync::CancellationToken;

const IDLE_UPDATE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-idle-updates-agent.ts"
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

/// R4, R5 and R15: idle changes update inspect, unknown updates become Items,
/// and a late tool update retains its Session Item after TurnEnded.
#[tokio::test]
async fn idle_mode_config_unknown_and_late_tool_updates_are_projected() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("idle-updates.json");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                IDLE_UPDATE_FIXTURE.to_owned(),
                receipt.display().to_string(),
                "malformed-tool".to_owned(),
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

    let initial_events = {
        let mut observed = Vec::new();
        while !observed.iter().any(|event| {
            matches!(event,
            SessionEvent::ItemStarted { item } if matches!(&item.kind,
                SessionItemKind::Unknown { source_kind } if source_kind == "future_idle_kind"))
        }) {
            observed.push(events.recv().await.expect("event sink remains open"));
        }
        observed
    };
    assert!(initial_events.iter().any(|event| matches!(event,
        SessionEvent::ItemStarted { item } if item.kind == SessionItemKind::ModeChange)));
    assert!(initial_events.iter().any(|event| matches!(event,
        SessionEvent::ItemStarted { item } if item.kind == SessionItemKind::ConfigChange)));
    assert!(initial_events.iter().any(|event| matches!(event,
        SessionEvent::ItemStarted { item } if matches!(&item.kind,
            SessionItemKind::Unknown { source_kind } if source_kind == "future_idle_kind"))));
    assert!(matches!(
        initial_events.first(),
        Some(SessionEvent::CapabilitiesChanged { .. })
    ));
    let settings = initial_events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::SettingsChanged { settings } => Some(settings),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(settings.len(), 3, "create, idle mode, idle config");
    assert_eq!(settings[0].mode.as_deref(), Some("auto"));
    assert_eq!(settings[1].mode.as_deref(), Some("ask"));
    assert_eq!(settings[2].model.as_deref(), Some("b"));
    let catalog = client
        .settings_catalog(&session_id)
        .expect("catalog remains available");
    assert_eq!(catalog.effective_settings().mode.as_deref(), Some("ask"));
    assert_eq!(catalog.effective_settings().model.as_deref(), Some("b"));

    client
        .submit_with_approval_dispatch_for_input(
            session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Run".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt ends");
    crate::acp_owner_fixture::acp_wire_capture::release_fixture(&receipt, ".release-late")
        .expect("release tool update while idle");
    let later_events = {
        let mut observed = Vec::new();
        loop {
            let event = events.recv().await.expect("event sink remains open");
            let late_update = matches!(&event, SessionEvent::ItemUpdated { item }
                if item.item_id == "late-tool" && matches!(&item.kind,
                    SessionItemKind::ToolCall { status: ToolCallStatus::Completed, .. }));
            observed.push(event);
            if late_update {
                break observed;
            }
        }
    };
    let end_index = later_events
        .iter()
        .position(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .expect("Turn ended before late update");
    assert!(end_index + 1 < later_events.len());
    assert!(
        later_events.iter().all(|event| match event {
            SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                item.item_id != "malformed-late-tool"
            }
            _ => true,
        }),
        "an idle continuation created an item from a malformed announcement: {later_events:?}",
    );
    client.shutdown().await;
}
