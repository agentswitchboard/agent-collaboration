//! Native mode reporting and managed permission dispatch on start and restore.

#![expect(
    clippy::expect_used,
    reason = "A test fixture with missing wire evidence or settings must fail immediately."
)]

use crate::acp_owner_fixture::FixtureClient as AgentSessionClient;
use acp_client_runtime::{
    ApprovalPortOutcome, EventSinkClosed, ExternalProviderApprovalRefusalReason as Reason,
    ExternalProviderLaunch, ExternalProviderPromptOutcome, ExternalProviderRuntimeError,
    FastRequest, HistoryReplayFuture, InteractionFuture, InteractionPort,
    InvalidSettingSessionDisposition, ProviderPersistenceTarget, ProviderSettingRequest,
    RefusedApprovalOffer, RequestedProviderSettings, SessionEventSink, SessionRestoreSetup,
    SessionWorkRoots,
};
use provider_session_machines::{EffectiveProviderSettings, FastObserved};
use provider_session_machines::{
    ProviderSettingKind,
    session_lifecycle_machine::RestoreVia,
    session_owner::{ObservationCause, RestoreResult},
};
use serde_json::{Value, json};
use session_event_model::{
    ApprovalRequest, InputId, SessionEvent, SettingApplicationIntent,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const PERMISSION_MODE_AGENT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../verification/fixtures/permission-mode-agent.ts"
);

#[derive(Clone)]
pub(crate) struct PromptApprovalContext {
    input: InputId,
    binding_retirement: CancellationToken,
    managed_cancellation: CancellationToken,
}

pub(crate) struct CancellingApprovals(Option<ManagedInteractionRefusal>);
impl InteractionPort for CancellingApprovals {
    type Context = PromptApprovalContext;
    type OperationId = InputId;
    fn operation_id(context: &Self::Context) -> Self::OperationId {
        context.input.clone()
    }
    fn binding_retirement(context: &Self::Context) -> CancellationToken {
        context.binding_retirement.clone()
    }
    fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
        self.0
    }
    fn cancel_after_managed_refusal(&self, context: Self::Context) -> InteractionFuture<'_, ()> {
        Box::pin(async move { context.managed_cancellation.cancel() })
    }
    fn request_approval(
        &self,
        _context: Self::Context,
        _request: ApprovalRequest,
        _turn: acp_client_runtime::FixtureCancellation,
        _agent: acp_client_runtime::FixtureCancellation,
    ) -> InteractionFuture<'_, ApprovalPortOutcome> {
        Box::pin(async { ApprovalPortOutcome::Cancelled })
    }
    fn request_question(
        &self,
        _context: Self::Context,
        _request: session_event_model::QuestionRequest,
        _turn: acp_client_runtime::FixtureCancellation,
        _agent: acp_client_runtime::FixtureCancellation,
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

include!("permission_mode_fixture_cases.rs");

impl Fixture {
    fn saved_setup(&self, mode: &str) -> SessionRestoreSetup {
        SessionRestoreSetup {
            requested_mode: Some(mode.to_owned()),
            scratch_folder: Some(self.scratch.clone()),
            workspace_plugin_paths: Vec::new(),
            work_roots: SessionWorkRoots {
                router_auto: mode == "auto",
                ..Default::default()
            },
        }
    }

    async fn restore(
        &self,
        session: &str,
        setup: SessionRestoreSetup,
        via: RestoreVia,
    ) -> RestoreResult {
        self.client
            .restore(session.to_owned(), self.project.clone(), setup, via)
            .await
            .expect("the owner restores the session")
    }

    fn current_mode(&self, session: &str) -> String {
        self.client
            .settings_catalog(session)
            .expect("catalog of the owner run")
            .effective_settings()
            .mode
            .expect("fixture reports a mode")
    }

    fn mode_requests(&self, session: &str) -> Vec<String> {
        self.receipt()
            .get("modeRequests")
            .and_then(Value::as_array)
            .expect("mode requests")
            .iter()
            .filter(|request| request.get("sessionId").and_then(Value::as_str) == Some(session))
            .map(|request| {
                request
                    .get("value")
                    .and_then(Value::as_str)
                    .expect("mode value")
                    .to_owned()
            })
            .collect()
    }
}

#[tokio::test]
async fn refused_auto_reports_the_mode_without_holding_input() {
    let fixture = Fixture::start(&["reject-mode"]).await;
    let created = fixture.create("auto").await;
    let Err(ExternalProviderRuntimeError::CreatedWithoutSettings {
        provider_session_id: session,
        failed,
        ..
    }) = created
    else {
        panic!("a definite Auto refusal keeps the session: {created:?}");
    };

    assert_eq!(failed.kind, ProviderSettingKind::Mode);
    assert_eq!(failed.value, "auto");
    assert_eq!(fixture.current_mode(&session), "default");
    fixture
        .prompt_in_folder_edit(&session)
        .await
        .expect("the known refusal leaves input available");
    let receipt = fixture.receipt();
    assert_eq!(receipt["prompts"], json!([session]));
    assert_eq!(
        receipt.pointer("/permissionAnswers/0/answer/outcome/outcome"),
        Some(&json!("cancelled"))
    );
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn closed_invalid_start_retires_the_route() {
    let closing = Fixture::start(&["advertise-close"]).await;
    let closed = closing.create("yolo").await;
    let closed_session = closing.receipt()["sessions"][0]["sessionId"]
        .as_str()
        .expect("session ID")
        .to_owned();
    assert!(
        matches!(
            closed,
            Err(ExternalProviderRuntimeError::InvalidSetting {
                disposition: InvalidSettingSessionDisposition::Closed,
                ..
            })
        ),
        "{closed:?}"
    );
    assert_eq!(closing.receipt()["closes"], json!([closed_session]));
    assert!(closing.client.settings_catalog(&closed_session).is_none());
    closing.client.shutdown().await;

    let control = Fixture::start(&[]).await;
    let kept = control.create("yolo").await;
    let kept_session = control.receipt()["sessions"][0]["sessionId"]
        .as_str()
        .expect("session ID")
        .to_owned();
    assert!(
        matches!(
            kept,
            Err(ExternalProviderRuntimeError::InvalidSetting {
                disposition: InvalidSettingSessionDisposition::RemainsCreated,
                ..
            })
        ),
        "{kept:?}"
    );
    assert!(control.client.settings_catalog(&kept_session).is_some());
    control.client.shutdown().await;
}

#[tokio::test]
async fn a_restored_auto_session_gets_its_folders_and_its_mode() {
    let fixture = Fixture::start(&["advertise-restore", "restored-in-auto"]).await;
    let cases = [
        ("loaded-session", RestoreVia::Load, "session/load"),
        ("resumed-session", RestoreVia::Resume, "session/resume"),
    ];
    for (id, via, _) in cases {
        fixture.restore(id, fixture.saved_setup("auto"), via).await;
        assert_eq!(fixture.current_mode(id), "auto");
        assert!(fixture.mode_requests(id).is_empty());
        assert_eq!(fixture.current_mode(id), "auto");
    }
    let restores = fixture.receipt()["restores"].clone();
    let restores = restores.as_array().expect("restore requests");
    assert_eq!(restores.len(), cases.len());
    for (restore, (id, _, method)) in restores.iter().zip(cases) {
        assert_eq!(restore["sessionId"], id);
        assert_eq!(restore["method"], method);
        assert_eq!(restore["additionalDirectories"], json!([fixture.scratch]));
    }
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn managed_refusal_applies_inside_and_outside_auto_roots() {
    let fixture = Fixture::start_managed("claude", &[]).await;
    let session = fixture
        .create("auto")
        .await
        .expect("created in Auto")
        .provider_session_id;
    fixture
        .assert_managed_refusal(&session, &fixture.scratch.join("note.txt"))
        .await;
    let outside = fixture
        .scratch
        .parent()
        .expect("scratch parent")
        .join("other.txt");
    fixture.assert_managed_refusal(&session, &outside).await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn default_refuses_in_folder_edits_under_managed_refusal() {
    let fixture = Fixture::start_managed("claude", &[]).await;
    let session = fixture
        .create("default")
        .await
        .expect("created in default")
        .provider_session_id;
    fixture
        .assert_managed_refusal(&session, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_live_mode_update_preserves_approval_dispatch() {
    let fixture = Fixture::start_managed("claude", &["leave-auto-after-first-edit"]).await;
    let session = fixture
        .create("auto")
        .await
        .expect("created in Auto")
        .provider_session_id;
    fixture
        .assert_managed_refusal(&session, &fixture.scratch.join("note.txt"))
        .await;
    assert_eq!(fixture.current_mode(&session), "default");

    fixture
        .assert_managed_refusal(&session, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn only_confirmed_explicit_mode_sets_change_the_runs_auto_request() {
    let fixture = Fixture::start_managed("claude", &["advertise-restore"]).await;
    let session = "restored-default";
    fixture
        .restore(session, fixture.saved_setup("default"), RestoreVia::Resume)
        .await;

    let auto = fixture
        .set_mode(session, "auto")
        .await
        .expect("Auto confirmed");
    assert_eq!(auto.mode.as_deref(), Some("auto"));
    fixture
        .assert_managed_refusal(session, &fixture.scratch.join("note.txt"))
        .await;

    let default = fixture
        .set_mode(session, "default")
        .await
        .expect("default confirmed");
    assert_eq!(default.mode.as_deref(), Some("default"));
    fixture
        .assert_managed_refusal(session, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn refused_and_unconfirmed_explicit_auto_sets_leave_the_prior_request() {
    for behaviour in ["reject-mode", "malformed-mode-reply"] {
        let fixture = Fixture::start_managed("claude", &["advertise-restore", behaviour]).await;
        let session = "restored-default";
        fixture
            .restore(session, fixture.saved_setup("default"), RestoreVia::Resume)
            .await;
        let result = fixture.set_mode(session, "auto").await;
        match behaviour {
            "reject-mode" => assert!(matches!(
                result,
                Err(ExternalProviderRuntimeError::SettingFailed { .. })
            )),
            _ => assert!(matches!(
                result,
                Err(ExternalProviderRuntimeError::SettingOutcomeUnknown { .. })
            )),
        }
        fixture.client.shutdown().await;
    }
}

#[tokio::test]
async fn a_session_the_agent_restores_out_of_auto_is_set_back_to_auto() {
    let fixture = Fixture::start_managed("claude", &["advertise-restore"]).await;
    let id = "resumed-session";
    fixture
        .restore(id, fixture.saved_setup("auto"), RestoreVia::Resume)
        .await;
    assert_eq!(fixture.mode_requests(id), ["auto"]);
    assert_eq!(fixture.current_mode(id), "auto");
    fixture
        .assert_managed_refusal(id, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_session_recorded_in_default_that_restores_in_auto_ends_in_default() {
    let fixture =
        Fixture::start_managed("claude", &["advertise-restore", "restored-in-auto"]).await;
    let id = "loaded-session";
    fixture
        .restore(id, fixture.saved_setup("default"), RestoreVia::Load)
        .await;
    assert_eq!(fixture.mode_requests(id), ["default"]);
    assert_eq!(fixture.current_mode(id), "default");
    fixture
        .assert_managed_refusal(id, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_restore_whose_mode_set_fails_shows_the_mismatch() {
    let fixture = Fixture::start_managed("claude", &["advertise-restore", "reject-mode"]).await;
    let id = "resumed-session";
    fixture
        .restore(id, fixture.saved_setup("auto"), RestoreVia::Resume)
        .await;
    assert_eq!(fixture.mode_requests(id), ["auto"]);
    assert_eq!(fixture.current_mode(id), "default");
    fixture
        .assert_managed_refusal(id, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_refused_stricter_restore_reports_auto_without_granting_it() {
    let fixture = Fixture::start_managed(
        "claude",
        &["advertise-restore", "restored-in-auto", "reject-mode"],
    )
    .await;
    let id = "loaded-session";
    let restored = fixture
        .restore(id, fixture.saved_setup("default"), RestoreVia::Load)
        .await;
    assert_eq!(fixture.mode_requests(id), ["default"]);
    assert_eq!(fixture.current_mode(id), "auto");
    assert_eq!(
        restored
            .observed
            .get(&ProviderSettingKind::Mode)
            .and_then(|evidence| evidence.cause),
        Some(ObservationCause::Refused),
    );
    fixture
        .assert_managed_refusal(id, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_refused_default_restore_never_grants_the_agents_auto_fallback() {
    let fixture = Fixture::start_managed(
        "claude-without-auto",
        &[
            "advertise-restore",
            "restored-in-accept-edits",
            "reject-mode",
        ],
    )
    .await;
    let id = "loaded-session";
    let restored = fixture
        .restore(id, fixture.saved_setup("default"), RestoreVia::Load)
        .await;
    assert_eq!(fixture.mode_requests(id), ["default"]);
    assert_eq!(fixture.current_mode(id), "acceptEdits");
    assert_eq!(
        restored
            .observed
            .get(&ProviderSettingKind::Mode)
            .and_then(|evidence| evidence.cause),
        Some(ObservationCause::Refused),
    );
    fixture
        .assert_managed_refusal(id, &fixture.scratch.join("note.txt"))
        .await;
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_restore_without_a_recorded_setup_sends_no_mode_request() {
    let fixture = Fixture::start(&["advertise-restore", "restored-in-auto"]).await;
    let id = "old-session";
    fixture
        .restore(id, SessionRestoreSetup::default(), RestoreVia::Resume)
        .await;
    let receipt = fixture.receipt();
    let directories = &receipt["restores"][0]["additionalDirectories"];
    assert!(
        directories.is_null() || *directories == json!([]),
        "{receipt}"
    );
    assert!(fixture.mode_requests(id).is_empty());
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_restore_without_saved_mode_still_dispatches_edits() {
    let fixture = Fixture::start(&["advertise-restore"]).await;
    let created = fixture.create("auto").await.expect("created in Auto");
    let id = created.provider_session_id;
    fixture
        .client
        .end_session_actor(id.clone())
        .await
        .expect("retired Auto run");

    fixture
        .restore(
            &id,
            SessionRestoreSetup {
                requested_mode: Some("default".to_owned()),
                scratch_folder: Some(fixture.project.join("removed-scratch")),
                workspace_plugin_paths: Vec::new(),
                work_roots: SessionWorkRoots::default(),
            },
            RestoreVia::Resume,
        )
        .await;

    assert_eq!(fixture.current_mode(&id), "default");
    fixture
        .prompt_in_folder_edit(&id)
        .await
        .expect("the restored input runs");
    assert_eq!(
        fixture
            .receipt()
            .pointer("/permissionAnswers/0/answer/outcome/outcome"),
        Some(&json!("cancelled")),
    );
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn a_restored_session_keeps_fast_off() {
    let fixture = Fixture::start(&["offer-fast", "advertise-restore", "restore-fast-on"]).await;
    let created = fixture
        .client
        .create_session_with_settings(
            fixture.project.clone(),
            Some(fixture.scratch.clone()),
            RequestedProviderSettings {
                mode: Some("auto".to_owned()),
                fast: FastRequest::OffIfOffered,
                ..Default::default()
            },
        )
        .await
        .expect("created with Fast off");
    let id = created.provider_session_id;
    fixture
        .client
        .end_session_actor(id.clone())
        .await
        .expect("retired original run");
    fixture
        .restore(&id, fixture.saved_setup("auto"), RestoreVia::Resume)
        .await;

    assert_eq!(
        fixture.receipt()["fastRequests"],
        json!([
            {"sessionId": id, "value": "false"},
            {"sessionId": id, "value": "false"},
        ])
    );
    assert_eq!(
        fixture
            .client
            .settings_catalog(&id)
            .expect("owner catalog")
            .fast_observed(),
        FastObserved::Off,
    );
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn an_unoffered_saved_mode_still_accepts_input_on_the_restored_session() {
    let fixture = Fixture::start_in_profile(
        "claude-without-auto-or-accept-edits",
        &["advertise-restore", "restored-in-auto"],
    )
    .await;
    let id = "resumed-session";
    fixture
        .restore(id, fixture.saved_setup("acceptEdits"), RestoreVia::Resume)
        .await;
    assert_eq!(fixture.current_mode(id), "auto");
    assert!(fixture.mode_requests(id).is_empty());
    fixture
        .prompt_in_folder_edit(id)
        .await
        .expect("the restored session accepts input");
    fixture
        .client
        .accept_session_settings(id.to_owned())
        .await
        .expect("Accept after restore");
    let receipt = fixture.receipt();
    assert_eq!(receipt["prompts"], json!([id]));
    assert_eq!(
        receipt.pointer("/permissionAnswers/0/answer/outcome/outcome"),
        Some(&json!("cancelled")),
    );
    fixture.client.shutdown().await;
}
