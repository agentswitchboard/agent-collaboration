//! Scripted ACP permission exchanges over a real stdio subprocess.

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
use session_event_model::{ApprovalRequest, ApprovalScope, SessionEvent};
use tokio_util::sync::CancellationToken;

const PERMISSION_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/permission-offer-agent.ts"
);

#[derive(Default)]
struct CaptureInteractionPort {
    accepted: Mutex<Option<ApprovalRequest>>,
    refused: Mutex<Option<RefusedApprovalOffer>>,
}

impl InteractionPort for CaptureInteractionPort {
    type Context = ();
    type OperationId = u64;

    fn operation_id(_context: &Self::Context) -> Self::OperationId {
        1
    }
    fn binding_retirement(_context: &Self::Context) -> CancellationToken {
        CancellationToken::new()
    }

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    fn request_approval(
        &self,
        _context: Self::Context,
        request: ApprovalRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        Box::pin(async move {
            *self.accepted.lock().expect("capture lock") = Some(request);
            ApprovalPortOutcome::Selected {
                option_id: "allow-always".to_owned(),
                note: None,
            }
        })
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

    #[expect(
        clippy::expect_used,
        reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
    )]
    fn record_refusal(
        &self,
        _context: Self::Context,
        refusal: RefusedApprovalOffer,
    ) -> InteractionFuture<'_, ()> {
        Box::pin(async move {
            *self.refused.lock().expect("capture lock") = Some(refusal);
        })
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

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
async fn run_permission_fixture(mode: &str) -> (Arc<CaptureInteractionPort>, serde_json::Value) {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("agent-answer.json");
    let port = Arc::new(CaptureInteractionPort::default());
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                PERMISSION_FIXTURE.to_owned(),
                mode.to_owned(),
                receipt.to_string_lossy().into_owned(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Disclosed(
                "Cursor allowlist (Cursor decides whether global or per-project)",
            ),
        },
        Arc::clone(&port),
        Arc::new(NoopEventSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    let result = client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Run it".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    client.shutdown().await;
    assert!(result.is_ok(), "prompt result: {result:?}");
    let answer = serde_json::from_slice(&std::fs::read(receipt).expect("agent answer receipt"))
        .expect("agent answer JSON");
    (port, answer)
}

/// Oracle: specification R17 permits an allow-always-only offer and preserves
/// its exact ACP option ID and persistent destination.
#[tokio::test]
async fn persistent_only_offer_is_selectable_with_exact_agent_id() {
    let (port, answer) = run_permission_fixture("persistent").await;
    let request = port
        .accepted
        .lock()
        .expect("capture lock")
        .clone()
        .expect("request reached port");
    assert!(request.request_id.contains("fixture-session"));
    assert_eq!(request.options.iter().count(), 1);
    let choice = &request.options.iter().next().expect("option").choice;
    let ApprovalScope::Persistent { where_stored } = &choice.scope else {
        panic!("persistent choice must stay persistent");
    };
    assert_eq!(
        where_stored.as_str(),
        "Cursor allowlist (Cursor decides whether global or per-project)"
    );
    assert_eq!(
        answer,
        serde_json::json!({"outcome":{"outcome":"selected","optionId":"allow-always"}})
    );
}

/// Oracle: specification R16 records a malformed refusal and ACP R1 answers
/// the pending permission request with cancelled.
#[tokio::test]
async fn duplicate_ids_are_recorded_as_refusal_and_answered_cancelled() {
    let (port, answer) = run_permission_fixture("duplicate").await;
    assert!(port.accepted.lock().expect("capture lock").is_none());
    let refusal = port
        .refused
        .lock()
        .expect("capture lock")
        .clone()
        .expect("refusal reached port");
    assert_eq!(
        refusal.reason,
        "permission options contain a duplicate identifier"
    );
    assert_eq!(refusal.options.len(), 2);
    assert_eq!(
        answer,
        serde_json::json!({"outcome":{"outcome":"cancelled"}})
    );
}
