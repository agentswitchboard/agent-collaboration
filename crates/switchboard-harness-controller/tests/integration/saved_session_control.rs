//! The supervisor must not ask an unloaded harness for capabilities before
//! saving a close, or revive one to inspect, replay or reopen its record.
use super::{NoCentralRegistration, ReplayCapture, SCRIPTED_SESSION, ScriptedHarness};
use collaboration_contracts::{SessionTokenAtCreation, SessionTokenIssuanceFuture};
use collaboration_protocol::{
    ConversationAdmissionState, ConversationCloseRequest, ConversationCreateRequest,
    ConversationLoadRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationReopenRequest,
    ConversationResumeRequest, OperationId, ProviderIdentity, ProviderOperationEffect,
    ProviderSessionInspectRequest, ProviderSessionState, ProviderSettingsFailure, SessionRef,
};
use futures_util::future::BoxFuture;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
    SessionState,
};
use std::sync::Arc;
use switchboard_harness_controller::{
    external_provider_supervisor::{
        ConnectionShutdown, ExternalProviderBinding, ExternalProviderSupervisor, HarnessConnection,
        PromptRefusal,
        controller_ports::{FullAccessGuardPort, SessionTitleSinkPort},
        failure,
        supervisor_builder::ExternalProviderSupervisorBuilder,
    },
    session_owner_lifecycle_reports::SessionHarnessProvider,
};
use switchboard_session_events::ProviderSessionEventHub;
use switchboard_session_store::{SharedSessionStore, store_fixture::StoreFixture};
use switchboard_session_store_contracts::SessionDesiredState;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

struct UnusedProvider;

impl HarnessConnection for UnusedProvider {
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        ScriptedHarness::new(tasks, ReplayCapture::Complete).0
    }
    fn capabilities(&self, _: Option<CapabilityReport>) -> RequestFuture<'_, CapabilityReport> {
        panic!("an asleep session must not probe the harness")
    }
    fn prepare_prompt(
        &self,
        _: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        panic!("a closed session must not prepare input")
    }
    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }
    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        Box::pin(async { ConnectionShutdown::Stopped })
    }
}

impl SessionTokenAtCreation for UnusedProvider {
    fn request<'a>(&'a self, _: &'a SessionRef) -> SessionTokenIssuanceFuture<'a> {
        panic!("changing a saved state must not create a session")
    }
}
impl FullAccessGuardPort for UnusedProvider {
    fn registration_required(&self) -> bool {
        false
    }
    fn check_session_control_target<'a>(
        &'a self,
        _: &'a OperationId,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>> {
        panic!("no registrar for a legacy session")
    }
    fn use_elevation_approval<'a>(
        &'a self,
        _: &'a SessionRef,
        _: &'a workspace_ids::SessionApprovalId,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), ProviderSettingsFailure>> {
        panic!("no elevation")
    }
    fn use_create_approval<'a>(
        &'a self,
        _: &'a ConversationCreateRequest,
        _: Option<&'a workspace_ids::WorkspaceId>,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>> {
        panic!("no create")
    }
}
impl SessionTitleSinkPort for UnusedProvider {
    fn publish<'a>(&'a self, _: &'a SessionRef, _: &'a str) -> BoxFuture<'a, Result<(), String>> {
        panic!("no rename")
    }
}

#[expect(
    clippy::result_large_err,
    reason = "Tests assert the controller's typed refusal."
)]
async fn settlement(
    supervisor: &ExternalProviderSupervisor,
    operation_id: OperationId,
) -> Result<ConversationOperationSettlement, ConversationOperationFailure> {
    let response = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 10.try_into().unwrap(),
        })
        .await?;
    let ConversationOperationWaitOutput::Available { settlement } = response.output else {
        panic!("saved state change did not settle")
    };
    Ok(settlement)
}

fn asleep_supervisor(
    fixture: &StoreFixture<router_clock::ManualClock>,
    hub: Arc<ProviderSessionEventHub>,
    retirement: CancellationToken,
) -> ExternalProviderSupervisor {
    let (supervisor, _) = ExternalProviderSupervisorBuilder {
        managed: Vec::new(),
        bindings: vec![ExternalProviderBinding::new(
            fixture.binding.clone(),
            Arc::new(UnusedProvider),
            Arc::default(),
            retirement,
            None,
            None,
            Arc::new(|_| {}),
        )],
        store: Arc::new(SharedSessionStore::new(fixture.store.clone())),
        owner_hub: hub,
        prepare_scratch: None,
        clock: fixture.clock.clone(),
        session_token_at_creation: Arc::new(UnusedProvider),
        mcp_tokens: None,
        authority: Arc::new(UnusedProvider),
        titles: Arc::new(UnusedProvider),
        central_registration_stop: CancellationToken::new(),
        operation_tasks: TaskTracker::new(),
    }
    .build()
    .unwrap();
    supervisor
}

#[tokio::test]
async fn work_admission_keeps_identical_session_ids_on_different_endpoints_separate() {
    use switchboard_session_store_contracts::SavedSessionCommand;
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = StoreFixture::new(clock.clone()).await;
    let cursor = fixture.record_session("recorded-unloaded").await;
    let hub = Arc::new(ProviderSessionEventHub::new(
        clock,
        Arc::new(NoCentralRegistration),
    ));
    let supervisor = asleep_supervisor(&fixture, hub, CancellationToken::new());
    let mut store = fixture.store.lock().await;
    let mut claude = store.session_record(&cursor).await.unwrap().unwrap();
    claude.target.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    store.record_session(&claude).await.unwrap();
    assert!(
        store
            .set_session_desired_state(
                &claude.target,
                SessionDesiredState::Closed { closed_at_ms: 1 },
                1
            )
            .await
            .unwrap()
    );
    drop(store);
    for command in [SavedSessionCommand::Load, SavedSessionCommand::Prompt] {
        supervisor
            .authorize_provider_work(&cursor, command)
            .await
            .unwrap();
        let denied = supervisor
            .authorize_provider_work(&claude.target, command)
            .await
            .unwrap_err();
        assert_eq!(denied.kind, ConversationOperationFailureKind::SessionClosed);
        assert_eq!(denied.effect, ProviderOperationEffect::None);
    }
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn asleep_session_close_refusal_replay_and_reopen_do_not_start_a_harness() {
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = StoreFixture::new(clock.clone()).await;
    let target = fixture.record_session(SCRIPTED_SESSION).await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let hub = Arc::new(ProviderSessionEventHub::new(
        clock.clone(),
        Arc::new(NoCentralRegistration),
    ));
    let retirement = CancellationToken::new();
    let supervisor = asleep_supervisor(&fixture, hub.clone(), retirement.clone());
    let record = fixture
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    let close = || ConversationCloseRequest {
        operation_id: OperationId::generate(),
        generation: None,
        target: target.clone(),
        requested_by: record.created_by.clone(),
        approver: record.approver.clone(),
    };
    assert_eq!(
        supervisor.live_binding(&target),
        Some(fixture.binding.clone())
    );
    let mut stale = close();
    stale.generation = Some(fixture.binding.generation.clone());
    let denied = close();
    let denied_id = denied.operation_id.clone();
    let denied_submission = supervisor
        .close_with_authority(denied, move |target, _| async move {
            Err(failure(
                ConversationOperationFailureKind::NotAuthorized,
                ConversationOperationFailureStage::Admission,
                ProviderOperationEffect::None,
                "not authorized",
                denied_id,
                Some(target),
            ))
        })
        .await
        .unwrap();
    let refusal = settlement(&supervisor, denied_submission.operation.operation_id)
        .await
        .unwrap_err();
    assert_eq!(
        refusal.kind,
        ConversationOperationFailureKind::NotAuthorized
    );
    assert_eq!(refusal.effect, ProviderOperationEffect::None);
    let saved = fixture
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.desired_state, SessionDesiredState::Open);
    let lost = close();
    let lost_id = lost.operation_id.clone();
    let submitted = supervisor
        .close_with_authority(lost, move |target, _| async move {
            Err(failure(
                ConversationOperationFailureKind::OutcomeUnknown,
                ConversationOperationFailureStage::Settlement,
                ProviderOperationEffect::Unknown,
                "lost reply",
                lost_id,
                Some(target),
            ))
        })
        .await
        .unwrap();
    let lost = settlement(&supervisor, submitted.operation.operation_id)
        .await
        .unwrap_err();
    assert_eq!(lost.kind, ConversationOperationFailureKind::OutcomeUnknown);
    assert_eq!(
        fixture
            .store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .unwrap()
            .desired_state,
        SessionDesiredState::Open
    );
    let request = close();
    supervisor.close(request.clone()).await.unwrap();
    assert!(matches!(
        settlement(&supervisor, request.operation_id.clone())
            .await
            .unwrap(),
        ConversationOperationSettlement::Closed {
            router_closed: true,
            ..
        }
    ));
    assert_eq!(hub.live_state(&board).await, Some(SessionState::Closed));
    assert_eq!(
        supervisor
            .inspect_session(ProviderSessionInspectRequest {
                target: target.clone()
            })
            .await
            .unwrap()
            .state,
        ProviderSessionState::Closed
    );
    let replay = supervisor
        .close_with_authority(request, |_, _| async {
            panic!("replayed close must not run again")
        })
        .await
        .unwrap();
    assert_eq!(replay.admission, ConversationAdmissionState::Existing);

    let load = supervisor
        .load(ConversationLoadRequest {
            operation_id: OperationId::generate(),
            generation: None,
            target: target.clone(),
            working_directory: record.working_directory.clone(),
            requested_by: record.created_by.clone(),
            approver: record.approver.clone(),
            requested_policy: record.requested_policy.clone(),
        })
        .await
        .unwrap_err();
    let resume = supervisor
        .resume(ConversationResumeRequest {
            operation_id: OperationId::generate(),
            generation: None,
            target: target.clone(),
            working_directory: record.working_directory,
            requested_by: record.created_by.clone(),
            approver: record.approver.clone(),
            requested_policy: record.requested_policy,
        })
        .await
        .unwrap_err();
    for refusal in [load, resume] {
        assert_eq!(
            refusal.kind,
            ConversationOperationFailureKind::SessionClosed
        );
        assert_eq!(refusal.effect, ProviderOperationEffect::None);
    }
    let reopen_id = OperationId::generate();
    supervisor
        .reopen(ConversationReopenRequest {
            operation_id: reopen_id.clone(),
            generation: None,
            target: target.clone(),
            requested_by: record.created_by,
            approver: record.approver,
        })
        .await
        .unwrap();
    assert!(matches!(
        settlement(&supervisor, reopen_id).await.unwrap(),
        ConversationOperationSettlement::Reopened { .. }
    ));
    assert_eq!(hub.live_state(&board).await, Some(SessionState::Unloaded));
    supervisor
        .authorize_provider_work(
            &target,
            switchboard_session_store_contracts::SavedSessionCommand::Load,
        )
        .await
        .unwrap();
    assert_eq!(
        fixture
            .store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .unwrap()
            .desired_state,
        SessionDesiredState::Open
    );
    assert!(supervisor.owner_session_snapshot(&target).is_none());
    retirement.cancel();
    assert!(supervisor.live_binding(&target).is_none());
    let fenced = supervisor
        .close_with_authority(stale, |_, _| async {
            panic!("a stale generation never reaches the registrar")
        })
        .await
        .unwrap_err();
    assert_eq!(
        fenced.kind,
        ConversationOperationFailureKind::StaleGeneration
    );
    assert_eq!(fenced.effect, ProviderOperationEffect::None);
    supervisor.shutdown().await.unwrap();
}
