//! Claude's connection auth update is private to the ACP back door.

use std::{path::PathBuf, sync::Arc};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget, RefusedApprovalOffer,
    SessionEventSink,
};
use session_event_model::{ApprovalRequest, ProviderAuthStatus, SessionEvent};
use tokio_util::sync::CancellationToken;

const AUTH_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-auth-agent.ts"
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

struct NoopEventSink;
impl SessionEventSink for NoopEventSink {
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

    fn publish(&self, _session_id: &str, _event: SessionEvent) -> Result<(), EventSinkClosed> {
        Ok(())
    }
}

struct CaptureEventSink(tokio::sync::mpsc::UnboundedSender<(String, SessionEvent)>);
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

    fn publish(&self, session_id: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.0
            .send((session_id.to_owned(), event))
            .map_err(|_| EventSinkClosed)
    }

    fn publish_connection_auth(
        &self,
        session: &str,
        auth_status: ProviderAuthStatus,
    ) -> Result<(), EventSinkClosed> {
        self.publish(
            session,
            SessionEvent::CapabilitiesChanged {
                capabilities: session_event_model::CapabilityReport {
                    auth_status,
                    ..Default::default()
                },
            },
        )
    }
}

/// Oracle: specification R23 decodes _auth/status_update as connection-scoped
/// authStatus, retaining kind and label only, never account or vendor details.
#[tokio::test]
async fn auth_update_before_first_session_is_shared_without_private_fields() {
    let root = tempfile::tempdir().expect("fixture root");
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![AUTH_FIXTURE.to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(NoopEventSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    let report = client.capability_report(&session_id).await;
    client.shutdown().await;
    assert_eq!(
        report.auth_status,
        ProviderAuthStatus::Account {
            label: "Connected account".to_owned()
        }
    );
    let diagnostic = format!("{report:?}");
    assert!(!diagnostic.contains("private@example.invalid"));
    assert!(!diagnostic.contains("private"));
}

/// Oracle: specification R23 applies later auth changes to every Session's
/// capability report, without changing Session state by itself.
#[tokio::test]
async fn later_auth_change_publishes_capabilities_and_logged_out_status() {
    let root = tempfile::tempdir().expect("fixture root");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![AUTH_FIXTURE.to_owned(), "two-sessions".to_owned()],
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
    let second_session = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("second session opens");
    let receive_auth_change = async {
        let mut sessions = std::collections::BTreeSet::new();
        while sessions.len() < 2 {
            let (session, event) = events.recv().await.expect("event sink remains open");
            if let SessionEvent::CapabilitiesChanged { capabilities } = event
                && capabilities.auth_status == ProviderAuthStatus::LoggedOut
            {
                sessions.insert(session);
            }
        }
        sessions
    };
    let (prompt_result, capabilities) = tokio::join!(
        client.submit_with_approval_dispatch_for_input(
            session_id.clone(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Proceed".to_owned())
                        .expect("text prompt")
                ])
            ),
            (),
            None
        ),
        tokio::time::timeout(std::time::Duration::from_secs(2), receive_auth_change),
    );
    let observed = capabilities.expect("both sessions observe the auth notification");
    assert_eq!(
        observed,
        [session_id.clone(), second_session.clone()]
            .into_iter()
            .collect()
    );
    prompt_result.expect("prompt ends");
    let report = client.capability_report(&session_id).await;
    let second_report = client.capability_report(&second_session).await;
    client.shutdown().await;
    assert_eq!(report.auth_status, ProviderAuthStatus::LoggedOut);
    assert_eq!(second_report.auth_status, ProviderAuthStatus::LoggedOut);
}

#[tokio::test]
async fn standard_agent_ignores_undeclared_connection_auth() {
    let root = tempfile::tempdir().expect("fixture root");
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![AUTH_FIXTURE.to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(NoopEventSink),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
    )
    .await
    .expect("fixture initializes");
    let session = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    assert_eq!(
        client.capability_report(&session).await.auth_status,
        ProviderAuthStatus::NotReported
    );
    client.shutdown().await;
}
