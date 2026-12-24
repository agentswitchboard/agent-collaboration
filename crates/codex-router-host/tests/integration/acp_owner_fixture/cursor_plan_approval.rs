//! Cursor create_plan is a blocking Approval with a preceding plan Item.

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
use session_event_model::{
    ApprovalRequest, ApprovalSubject, OptionsOrigin, QuestionRequest, QuestionResponse,
    SessionEvent, SessionItemKind,
};
use tokio_util::sync::CancellationToken;

const CREATE_PLAN_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/cursor-plan-agent.ts"
);

struct PlanPort {
    answer: ApprovalPortOutcome,
    captured: Mutex<Option<ApprovalRequest>>,
    order: Arc<Mutex<Vec<&'static str>>>,
}

impl InteractionPort for PlanPort {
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
        self.order.lock().expect("order").push("approval");
        *self.captured.lock().expect("approval capture") = Some(request);
        let answer = self.answer.clone();
        Box::pin(async move { answer })
    }
    fn request_question(
        &self,
        _context: Self::Context,
        _request: QuestionRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, QuestionResponse> {
        Box::pin(async { QuestionResponse::Cancelled })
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

struct PlanEventSink {
    items: Mutex<Vec<(String, session_event_model::SessionItem)>>,
    order: Arc<Mutex<Vec<&'static str>>>,
}
impl SessionEventSink for PlanEventSink {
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
        if let SessionEvent::ItemStarted { item } = event
            && item.kind == SessionItemKind::Plan
        {
            self.order.lock().expect("order").push("planItem");
            self.items
                .lock()
                .expect("items")
                .push((session_id.to_owned(), item));
        }
        Ok(())
    }
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
async fn run_plan_case(
    answer: ApprovalPortOutcome,
) -> (
    serde_json::Value,
    ApprovalRequest,
    Vec<&'static str>,
    Vec<(String, session_event_model::SessionItem)>,
) {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("create-plan-response.json");
    let order = Arc::new(Mutex::new(Vec::new()));
    let port = Arc::new(PlanPort {
        answer,
        captured: Mutex::new(None),
        order: Arc::clone(&order),
    });
    let sink = Arc::new(PlanEventSink {
        items: Mutex::new(Vec::new()),
        order: Arc::clone(&order),
    });
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                CREATE_PLAN_FIXTURE.to_owned(),
                receipt.to_string_lossy().into_owned(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        port.clone(),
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
            session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Plan".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        ),
    )
    .await
    .expect("plan exchange completes")
    .expect("prompt ends");
    client.shutdown().await;
    let response =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("response JSON");
    let request = port
        .captured
        .lock()
        .expect("approval capture")
        .clone()
        .expect("approval routed");
    let order = order.lock().expect("order").clone();
    let items = sink.items.lock().expect("items").clone();
    (response, request, order, items)
}

/// Oracle: a plan is visible before the Approver decides; Router-authored
/// option IDs and the plan Item link are explicit in the request.
#[tokio::test]
async fn create_plan_accepts_after_publishing_plan_item() {
    let (response, request, order, items) = run_plan_case(ApprovalPortOutcome::Selected {
        option_id: "plan.accept".to_owned(),
        note: None,
    })
    .await;
    assert_eq!(
        response["result"],
        serde_json::json!({"outcome":"accepted"})
    );
    assert_eq!(order, ["planItem", "approval"]);
    assert_eq!(request.title, "Migration plan");
    assert_eq!(request.options_origin, OptionsOrigin::RouterSynthesized);
    assert_eq!(
        request
            .options
            .iter()
            .map(|option| option.option_id.as_str())
            .collect::<Vec<_>>(),
        ["plan.accept", "plan.reject"]
    );
    assert!(
        matches!(request.subject, Some(ApprovalSubject::Plan { tool_call_id, plan_item_id })
        if tool_call_id == "plan-tool" && plan_item_id == items[0].1.item_id)
    );
    assert_eq!(items[0].0, "fixture-session");
    let text = items[0].1.text.as_deref().expect("plan text");
    for expected in [
        "Migration plan",
        "Move clients safely",
        "Ship in slices.",
        "Build client",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
}

#[tokio::test]
async fn create_plan_rejects_with_approver_note() {
    let (response, _, _, _) = run_plan_case(ApprovalPortOutcome::Selected {
        option_id: "plan.reject".to_owned(),
        note: Some("Revise the rollout".to_owned()),
    })
    .await;
    assert_eq!(
        response["result"],
        serde_json::json!({"outcome":"rejected","reason":"Revise the rollout"})
    );
}

#[tokio::test]
async fn create_plan_cancels_when_turn_is_cancelled() {
    let (response, _, _, _) = run_plan_case(ApprovalPortOutcome::Cancelled).await;
    assert_eq!(
        response["result"],
        serde_json::json!({"outcome":"cancelled"})
    );
}
