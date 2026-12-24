//! A real ACP subprocess proves that create settings finish before any prompt.

use std::{path::PathBuf, sync::Arc};

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderLaunch, HistoryReplayFuture,
    InteractionFuture, InteractionPort, ProviderPersistenceTarget, RefusedApprovalOffer,
    RequestedProviderSettings, SessionEventSink,
};
use router_clock::ManualClock;
use serde_json::json;
use session_event_model::{ApprovalRequest, SessionEvent};
use tokio_util::sync::CancellationToken;

use acp_client_runtime::approval_bridge_support::ScriptedPeer;

const SETTINGS_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-create-settings-agent.ts"
);

const FAILED_SETTINGS_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-failed-settings-agent.ts"
);

const LEGACY_MODE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-legacy-mode-agent.ts"
);

const SETTING_RESPONSE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-setting-response-agent.ts"
);

const HELD_SETTING_RESPONSE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-setting-response-agent.ts"
);

const SILENT_SETTING_RESPONSE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-setting-response-agent.ts"
);

const LEGACY_SETTING_RESPONSE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-setting-response-agent.ts"
);

const CLOSED_SETTINGS_SINK_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/provider-setting-response-agent.ts"
);

pub(crate) enum ApprovalPort {
    NoopInteractionPort,
    AllowOnce(std::sync::atomic::AtomicUsize),
}
use ApprovalPort::NoopInteractionPort;
impl ApprovalPort {
    pub(crate) fn counting() -> Self {
        Self::AllowOnce(std::sync::atomic::AtomicUsize::new(0))
    }
    pub(crate) fn asked(&self) -> usize {
        match self {
            Self::AllowOnce(count) => count.load(std::sync::atomic::Ordering::SeqCst),
            Self::NoopInteractionPort => 0,
        }
    }
}
impl InteractionPort for ApprovalPort {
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
        request: ApprovalRequest,
        _turn_cancellation: acp_client_runtime::FixtureCancellation,
        _agent_cancellation: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        if let Self::AllowOnce(count) = self {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if request
                .options
                .iter()
                .any(|option| option.option_id.as_str() == "allow")
            {
                return Box::pin(async {
                    ApprovalPortOutcome::Selected {
                        option_id: "allow".into(),
                        note: None,
                    }
                });
            }
        }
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

#[derive(Default)]
struct SettingsEventSink(std::sync::Mutex<Vec<session_event_model::SessionSettings>>);

impl SessionEventSink for SettingsEventSink {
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
    fn publish(&self, _session_id: &str, event: SessionEvent) -> Result<(), EventSinkClosed> {
        if let SessionEvent::SettingsChanged { settings } = event {
            self.0.lock().expect("settings events").push(settings);
        }
        Ok(())
    }
}

struct ClosedSettingsSink;
impl SessionEventSink for ClosedSettingsSink {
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
        if matches!(event, SessionEvent::SettingsChanged { .. }) {
            Err(EventSinkClosed)
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn closed_settings_sink_does_not_retire_the_created_session() {
    let root = tempfile::tempdir().expect("fixture root");
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![CLOSED_SETTINGS_SINK_FIXTURE.to_owned(), "closed".to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(ClosedSettingsSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("the owner created a live session");
    let completed = client
        .submit_with_approval_dispatch_for_input(
            session,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("still available".to_owned())
                        .expect("prompt text"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("provider prompt completes despite refused publication");
    assert_eq!(
        completed.stop_reason,
        session_event_model::StopReason::EndTurn
    );
    client.shutdown().await;
}

/// Oracle: specification R14 requires mode, model and effort to be applied
/// after session/new and before the first prompt, re-reading options each time.
#[tokio::test]
async fn create_applies_requested_settings_before_first_prompt() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("exchange.json");
    let sink = Arc::new(SettingsEventSink::default());
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                SETTINGS_FIXTURE.to_owned(),
                receipt.to_string_lossy().into_owned(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");

    let created = client
        .create_session_with_settings(
            root.path().to_path_buf(),
            None,
            RequestedProviderSettings {
                mode: Some("ask".to_owned()),
                model: Some("b".to_owned()),
                effort: Some("high".to_owned()),
                ..Default::default()
            },
        )
        .await
        .expect("settings applied");
    assert_eq!(created.effective_settings.mode.as_deref(), Some("ask"));
    assert_eq!(created.effective_settings.model.as_deref(), Some("b"));
    assert_eq!(created.effective_settings.effort.as_deref(), Some("high"));
    {
        let settings = sink.0.lock().expect("settings events");
        assert_eq!(settings.len(), 1);
        assert_eq!(settings[0].mode.as_deref(), Some("ask"));
        assert_eq!(settings[0].model.as_deref(), Some("b"));
        assert_eq!(settings[0].effort.as_deref(), Some("high"));
    }

    let prompt = client
        .submit_with_approval_dispatch_for_input(
            created.provider_session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Proceed".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    client.shutdown().await;
    assert!(prompt.is_ok(), "prompt result: {prompt:?}");
    let seen: Vec<String> =
        serde_json::from_slice(&std::fs::read(receipt).expect("receipt")).expect("receipt JSON");
    assert_eq!(seen, ["mode", "model", "effort", "prompt"]);
}

fn failure_fixture_launch(mode: &str, receipt: &std::path::Path) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: PathBuf::from("node"),
        arguments: vec![
            FAILED_SETTINGS_FIXTURE.to_owned(),
            mode.to_owned(),
            receipt.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
    }
}

/// Oracle: specification R14 rejects an unoffered value with advertised
/// choices and closes the newly created Session when close is supported.
#[tokio::test]
async fn invalid_first_setting_closes_created_session() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("closed.txt");
    let client = AgentSessionClient::initialize(
        failure_fixture_launch("invalid", &receipt),
        Arc::new(NoopInteractionPort),
        Arc::new(NoopEventSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let result = client
        .create_session_with_settings(
            root.path().to_path_buf(),
            None,
            RequestedProviderSettings {
                mode: Some("impossible".to_owned()),
                ..Default::default()
            },
        )
        .await;
    client.shutdown().await;
    let Err(acp_client_runtime::ExternalProviderRuntimeError::InvalidSetting {
        setting,
        value,
        advertised,
        disposition,
        ..
    }) = result
    else {
        panic!(
            "invalid setting result: {result:?}; close receipt: {:?}",
            std::fs::read_to_string(&receipt)
        )
    };
    assert_eq!(
        setting,
        provider_session_machines::ProviderSettingKind::Mode
    );
    assert_eq!(value, "impossible");
    assert_eq!(advertised, ["auto", "ask"]);
    assert_eq!(
        disposition,
        acp_client_runtime::InvalidSettingSessionDisposition::Closed
    );
    assert_eq!(
        std::fs::read_to_string(receipt).expect("close receipt"),
        "closed"
    );
}

/// R14 reports each part of a failed setup. A definite failure and an
/// untried setting leave the created session available for input.
#[tokio::test]
async fn definite_partial_setup_reports_settings_and_dispatches_input() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("accepted.txt");
    let client = AgentSessionClient::initialize(
        failure_fixture_launch("partial", &receipt),
        Arc::new(NoopInteractionPort),
        Arc::new(NoopEventSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let result = client
        .create_session_with_settings(
            root.path().to_path_buf(),
            None,
            RequestedProviderSettings {
                mode: Some("ask".to_owned()),
                model: Some("b".to_owned()),
                effort: Some("high".to_owned()),
                ..Default::default()
            },
        )
        .await;
    let Err(acp_client_runtime::ExternalProviderRuntimeError::CreatedWithoutSettings {
        provider_session_id,
        applied,
        failed,
        not_applied,
        ..
    }) = result
    else {
        panic!("partial setup result: {result:?}")
    };
    assert_eq!(provider_session_id, "fixture-session");
    assert_eq!(applied.len(), 1);
    assert_eq!(
        applied[0].kind,
        provider_session_machines::ProviderSettingKind::Mode
    );
    assert_eq!(
        failed.kind,
        provider_session_machines::ProviderSettingKind::Model
    );
    assert!(!failed.reason.as_str().contains("private agent detail"));
    assert_eq!(
        not_applied,
        vec![acp_client_runtime::NotAppliedProviderSetting {
            kind: provider_session_machines::ProviderSettingKind::Effort,
            value: "high".to_owned(),
        }]
        .into_boxed_slice()
    );
    assert!(!client.settings_unresolved(&provider_session_id));
    let prompt = client
        .submit_with_approval_dispatch_for_input(
            provider_session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Proceed".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    client.shutdown().await;
    assert!(prompt.is_ok(), "prompt after known refusal: {prompt:?}");
    assert_eq!(
        std::fs::read_to_string(receipt).expect("prompt receipt"),
        "prompt-after-accept"
    );
}

/// A caller may repair one failed setting without having to accept the
/// other untried values before sending input.
#[tokio::test]
async fn resolving_failed_kind_leaves_untried_kind_nonblocking() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("resolved.txt");
    let sink = Arc::new(SettingsEventSink::default());
    let client = AgentSessionClient::initialize(
        failure_fixture_launch("partial-set", &receipt),
        Arc::new(NoopInteractionPort),
        sink.clone(),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let created = client
        .create_session_with_settings(
            root.path().to_path_buf(),
            None,
            RequestedProviderSettings {
                mode: Some("ask".to_owned()),
                model: Some("b".to_owned()),
                effort: Some("high".to_owned()),
                ..Default::default()
            },
        )
        .await;
    let Err(acp_client_runtime::ExternalProviderRuntimeError::CreatedWithoutSettings {
        provider_session_id,
        ..
    }) = created
    else {
        panic!("partial setup result: {created:?}")
    };
    let effective = client
        .set_setting(
            provider_session_id.clone(),
            acp_client_runtime::ProviderSettingRequest {
                kind: provider_session_machines::ProviderSettingKind::Model,
                value: "b".to_owned(),
                intent: session_event_model::SettingApplicationIntent::ExplicitChange,
                expected_model: None,
            },
        )
        .await
        .expect("model setting applied");
    assert_eq!(effective.mode.as_deref(), Some("ask"));
    assert_eq!(effective.model.as_deref(), Some("b"));
    {
        let settings = sink.0.lock().expect("settings events");
        assert_eq!(settings.len(), 2, "create and set_setting each publish");
        assert_eq!(settings[0].mode.as_deref(), Some("ask"));
        assert_eq!(settings[0].model.as_deref(), Some("a"));
        assert_eq!(settings[1].model.as_deref(), Some("b"));
    }
    assert!(!client.settings_unresolved(&provider_session_id));
    let prompt = client
        .submit_with_approval_dispatch_for_input(
            provider_session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Proceed".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    client.shutdown().await;
    assert!(prompt.is_ok(), "prompt after setting: {prompt:?}");
    assert_eq!(
        std::fs::read_to_string(receipt).expect("prompt receipt"),
        "prompt-after-accept"
    );
}

/// Oracle: ACP v1 session modes are the fallback only when no mode config
/// option is offered (specification R14; session-modes.mdx).
#[tokio::test]
async fn legacy_mode_is_selected_before_prompt_when_no_mode_config_exists() {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("legacy-mode.txt");
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![
                LEGACY_MODE_FIXTURE.to_owned(),
                receipt.to_string_lossy().into_owned(),
            ],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(NoopEventSink),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let created = client
        .create_session_with_settings(
            root.path().to_path_buf(),
            None,
            RequestedProviderSettings {
                mode: Some("ask".to_owned()),
                ..Default::default()
            },
        )
        .await
        .expect("mode applied");
    assert_eq!(created.effective_settings.mode.as_deref(), Some("ask"));
    let prompt = client
        .submit_with_approval_dispatch_for_input(
            created.provider_session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Proceed".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await;
    client.shutdown().await;
    assert!(prompt.is_ok(), "prompt result: {prompt:?}");
    assert_eq!(
        std::fs::read_to_string(receipt).expect("receipt"),
        "mode-before-prompt"
    );
}

#[tokio::test]
async fn legacy_set_mode_auto_without_readback_dispatches_permission_requests() {
    let root = tempfile::tempdir().expect("fixture root");
    let base = root.path().canonicalize().expect("canonical fixture root");
    let project = base.join("project");
    let scratch = base.join("scratch");
    std::fs::create_dir(&project).expect("project folder");
    std::fs::create_dir(&scratch).expect("scratch folder");
    let (client_stream, agent_stream) = tokio::io::duplex(64 * 1024);
    let agent = tokio::spawn(serve_legacy_auto_approval(
        ScriptedPeer::new(agent_stream),
        scratch.join("note.txt"),
    ));
    let approvals = Arc::new(ApprovalPort::counting());
    let client = AgentSessionClient::initialize_in_process(
        client_stream,
        agent,
        approvals.clone(),
        Arc::new(NoopEventSink),
        Arc::new(acp_client_runtime::test_behavior::ClaudeLikeAutoBehavior),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    )
    .await
    .expect("legacy agent initializes");
    let created = client
        .create_session_with_settings(
            project,
            Some(scratch),
            RequestedProviderSettings {
                mode: Some("auto".to_owned()),
                ..Default::default()
            },
        )
        .await
        .expect("legacy mode acknowledgement settles create");
    assert_eq!(created.effective_settings.mode.as_deref(), Some("auto"));

    let result = client
        .submit_with_approval_dispatch_for_input(
            created.provider_session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Edit the note".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt completes after approval");
    assert_eq!(approvals.asked(), 1);
    assert_eq!(result.permission_refusal_reason, None);
    client.shutdown().await;
}

async fn serve_legacy_auto_approval(mut peer: ScriptedPeer, path: PathBuf) {
    let session = "legacy-auto-session";
    peer.answer_initialize().await;
    let new_session = peer.read().await;
    assert_eq!(new_session.get("method"), Some(&json!("session/new")));
    peer.send(
        json!({"jsonrpc":"2.0", "id":new_session.get("id"), "result":{
            "sessionId":session, "modes":{"currentModeId":"ask", "availableModes":[
                {"id":"ask", "name":"Ask"}, {"id":"auto", "name":"Auto"}
            ]}
        }}),
    )
    .await;
    let set_mode = peer.read().await;
    assert_eq!(set_mode.get("method"), Some(&json!("session/set_mode")));
    assert_eq!(set_mode.pointer("/params/modeId"), Some(&json!("auto")));
    peer.send(json!({"jsonrpc":"2.0", "id":set_mode.get("id"), "result":{}}))
        .await;

    let prompt = peer.read().await;
    assert_eq!(prompt.get("method"), Some(&json!("session/prompt")));
    let tool_call = json!({"toolCallId":"edit-note", "title":"Edit note", "kind":"edit",
        "locations":[{"path":path}]});
    peer.send(
        json!({"jsonrpc":"2.0", "method":"session/update", "params":{
            "sessionId":session, "update":{"sessionUpdate":"tool_call", "toolCallId":"edit-note",
                "title":"Edit note", "kind":"edit", "status":"pending"}
        }}),
    )
    .await;
    peer.send(
        json!({"jsonrpc":"2.0", "id":401, "method":"session/request_permission", "params":{
            "sessionId":session, "toolCall":tool_call,
            "options":[{"optionId":"allow", "name":"Allow once", "kind":"allow_once"}]
        }}),
    )
    .await;
    assert_eq!(
        peer.read().await,
        json!({"jsonrpc":"2.0", "id":401, "result":{
            "outcome":{"outcome":"selected","optionId":"allow"}
        }})
    );
    peer.send(json!({"jsonrpc":"2.0", "id":prompt.get("id"), "result":{"stopReason":"end_turn"}}))
        .await;
    std::future::pending::<()>().await;
}

fn setting_response_launch(mode: &str) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        executable: PathBuf::from("node"),
        arguments: vec![SETTING_RESPONSE_FIXTURE.to_owned(), mode.to_owned()],
        environment: Vec::new(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
    }
}

#[path = "create_settings_order/settings_tail_tests.rs"]
mod settings_tail_tests;
