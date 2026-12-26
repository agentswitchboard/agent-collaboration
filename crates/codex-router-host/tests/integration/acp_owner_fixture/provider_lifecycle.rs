//! ACP v1 list, resume, and close through one scripted agent subprocess.

#[path = "provider_behavior_lifecycle_test.rs"]
mod behavior_lifecycle;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget,
    ProviderPromptDispatchObservation, RefusedApprovalOffer, SessionEventSink,
};
use session_event_model::{ApprovalRequest, SessionEvent};
use tokio_util::sync::CancellationToken;

const LIFECYCLE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-lifecycle-agent.ts"
);

const UNADVERTISED_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-unadvertised-agent.ts"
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
struct CountingEventSink(AtomicUsize, Mutex<Vec<SessionEvent>>);
impl SessionEventSink for CountingEventSink {
    fn publish_skill_view(
        &self,
        _session_id: &str,
        _view: session_event_model::SkillView,
    ) -> Result<(), acp_client_runtime::EventSinkClosed> {
        Ok(())
    }

    fn begin_history_replay(&self, _session_id: &str) -> HistoryReplayFuture<'_> {
        self.0.fetch_add(1, Ordering::Relaxed);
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
    fn publish(&self, _session_id: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        self.1.lock().expect("session events").push(event);
        Ok(())
    }
}

fn fixture_launch(
    mode: &str,
    cwd: &std::path::Path,
    receipt: &std::path::Path,
) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: PathBuf::from("node"),
        arguments: vec![
            LIFECYCLE_FIXTURE.to_owned(),
            mode.to_owned(),
            cwd.to_string_lossy().into_owned(),
            receipt.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
    }
}

/// Oracle: ACP v1 sessionCapabilities.list/resume/close gate the three methods;
/// resume does not replay history (docs/protocol/v1/session-setup.mdx:205-278).
#[tokio::test]
async fn advertised_list_resume_and_idle_close_keep_wire_order() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("exchange.json");
    let sink = Arc::new(CountingEventSink::default());
    let client = AgentSessionClient::initialize(
        fixture_launch("idle-close", root.path(), &receipt),
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let listed = client
        .list_sessions(Some(root.path().to_path_buf()))
        .await
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].provider_session_id, "fixture-session");
    assert_eq!(listed[0].title.as_deref(), Some("Fixture session"));
    client
        .resume_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await
        .expect("resume");
    assert_eq!(sink.0.load(Ordering::Relaxed), 0, "resume does not replay");
    assert!(matches!(sink.1.lock().expect("session events").as_slice(),
        [SessionEvent::CapabilitiesChanged { .. }, SessionEvent::SettingsChanged { settings },
         SessionEvent::StateChanged { state: session_event_model::SessionState::Idle }]
            if settings.mode.is_none() && settings.model.is_none()));
    client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Hello".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt");
    client
        .close_session("fixture-session".to_owned())
        .await
        .expect("close");
    client.shutdown().await;
    let seen: Vec<String> =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("receipt JSON");
    assert_eq!(seen, ["list", "resume", "prompt", "close"]);
}

#[tokio::test]
async fn dropping_a_close_before_submission_leaves_the_run_usable() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("exchange.json");
    let client = AgentSessionClient::initialize(
        fixture_launch("aborted-close", root.path(), &receipt),
        Arc::new(NoopInteractionPort),
        Arc::new(CountingEventSink::default()),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    client
        .list_sessions(Some(root.path().to_path_buf()))
        .await
        .expect("list");
    client
        .resume_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await
        .expect("resume");
    client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("First".to_owned())
                        .expect("first prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("first prompt settles");

    let close = client.close_session("fixture-session".to_owned());
    drop(close);
    let second_prompt = client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Second".to_owned())
                        .expect("second prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    if second_prompt.is_ok() {
        client
            .close_session("fixture-session".to_owned())
            .await
            .expect("later close");
    }
    client.shutdown().await;
    assert!(
        second_prompt.is_ok(),
        "prompt after abandoned close: {second_prompt:?}"
    );
    let seen: Vec<String> =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("receipt JSON");
    assert_eq!(seen, ["list", "resume", "prompt", "prompt", "close"]);
}

#[tokio::test]
async fn dropped_close_waiter_keeps_the_wire_close_in_force() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("exchange.json");
    let ready_path = root.path().join("exchange.json.ready");
    let go_path = root.path().join("exchange.json.go");
    let sink = Arc::new(CountingEventSink::default());
    for path in [&ready_path, &go_path] {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(path)
                .status()
                .expect("create FIFO")
                .success()
        );
    }
    let client = Arc::new(
        AgentSessionClient::initialize(
            fixture_launch("held-close", root.path(), &receipt),
            Arc::new(NoopInteractionPort),
            sink.clone(),
            std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
        )
        .await
        .expect("fixture initializes"),
    );
    client
        .list_sessions(Some(root.path().to_path_buf()))
        .await
        .expect("list");
    client
        .resume_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await
        .expect("resume");
    client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("First".to_owned())
                        .expect("first prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("first prompt settles");
    let close_client = Arc::clone(&client);
    let close = tokio::spawn(async move {
        close_client
            .close_session("fixture-session".to_owned())
            .await
    });
    let ready = tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut pipe = std::fs::OpenOptions::new()
            .read(true)
            .open(ready_path)
            .expect("close reached agent");
        let mut ready = [0_u8; 1];
        pipe.read_exact(&mut ready).expect("close held");
        ready
    })
    .await
    .expect("barrier reader");
    assert_eq!(ready, [b'R']);
    close.abort();
    assert!(close.await.is_err(), "close waiter aborted");
    let blocked = client
        .submit_with_approval_dispatch_for_input(
            "fixture-session".to_owned(),
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Must not run".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    assert!(matches!(
        blocked,
        Err(acp_client_runtime::ExternalProviderRuntimeError::LocalNotFound)
    ));
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut pipe = std::fs::OpenOptions::new()
            .write(true)
            .open(go_path)
            .expect("release close");
        pipe.write_all(b"G").expect("release agent");
    })
    .await
    .expect("barrier writer");
    while !sink.1.lock().expect("session events").iter().any(|event| {
        matches!(
            event,
            SessionEvent::StateChanged {
                state: session_event_model::SessionState::Unloaded
            }
        )
    }) {
        tokio::task::yield_now().await;
    }
    client.shutdown().await;
    let seen: Vec<String> =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("receipt JSON");
    assert_eq!(
        seen,
        ["list", "resume", "prompt", "close"],
        "the retired run sends no new input"
    );
}

/// Oracle: specification R13 requires close to end the active Turn first;
/// R5 requires cancel to settle at the prompt result before closure.
#[tokio::test]
async fn close_cancels_running_turn_before_session_close() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("exchange.json");
    let client = AgentSessionClient::initialize(
        fixture_launch("running-close", root.path(), &receipt),
        Arc::new(NoopInteractionPort),
        Arc::new(CountingEventSink::default()),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    client
        .list_sessions(Some(root.path().to_path_buf()))
        .await
        .expect("list");
    client
        .resume_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await
        .expect("resume");
    let (dispatch_tx, dispatch_rx) = tokio::sync::oneshot::channel();
    let prompt = client.submit_with_approval_dispatch_for_input(
        "fixture-session".to_owned(),
        session_event_model::InputId::generate(),
        acp_client_runtime::ProviderTurnInput::Prompt(
            session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("Hello".to_owned()).expect("text prompt"),
            ]),
        ),
        (),
        Some(dispatch_tx),
    );
    tokio::pin!(prompt);
    let dispatched = tokio::select! {
        receipt = dispatch_rx => receipt.expect("prompt receipt"),
        result = &mut prompt => panic!("prompt settled before submission: {result:?}"),
    };
    assert_eq!(dispatched, ProviderPromptDispatchObservation::Submitted);
    let (close, prompt_result) = tokio::join!(
        client.close_session("fixture-session".to_owned()),
        &mut prompt,
    );
    client.shutdown().await;
    assert!(close.is_ok(), "close result: {close:?}");
    assert!(prompt_result.is_ok(), "prompt result: {prompt_result:?}");
    let seen: Vec<String> =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("receipt JSON");
    assert_eq!(seen, ["list", "resume", "prompt", "cancel", "close"]);
}

/// Oracle: ACP v1 session-setup requires the client to omit resume, close and
/// list requests unless each capability is advertised.
#[tokio::test]
async fn unadvertised_lifecycle_methods_send_no_acp_request() {
    let root = tempfile::tempdir().expect("fixture root");
    let marker = root.path().join("unexpected.txt");
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                UNADVERTISED_FIXTURE.to_owned(),
                marker.to_string_lossy().into_owned(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CountingEventSink::default()),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let listed = client.list_sessions(None).await;
    let loaded = client
        .load_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await;
    let resumed = client
        .resume_session("fixture-session".to_owned(), root.path().to_path_buf())
        .await;
    let closed = client.close_session("fixture-session".to_owned()).await;
    client.shutdown().await;
    assert!(matches!(
        listed,
        Err(
            acp_client_runtime::ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/list"
            }
        )
    ));
    assert!(matches!(
        loaded,
        Err(
            acp_client_runtime::ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/load"
            }
        )
    ));
    assert!(matches!(
        resumed,
        Err(
            acp_client_runtime::ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/resume"
            }
        )
    ));
    assert!(matches!(
        closed,
        Err(
            acp_client_runtime::ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/close"
            }
        )
    ));
    assert!(!marker.exists(), "unadvertised request never sent");
}
