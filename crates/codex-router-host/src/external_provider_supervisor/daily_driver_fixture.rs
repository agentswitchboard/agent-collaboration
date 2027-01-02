use super::{DriverScenario, Scenario};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use serde_json::json;
use switchboard_credentials_store::{CredentialsStore, SessionCredentialWrite};

use acp_client_runtime::{
    AutoPermissionMode, ModelMetadataSource, PreparedCompact, ProviderBehavior, ProviderError,
    ProviderFacts, ProviderInitializationAuthentication, ProviderUpdate, SessionWorkRoots,
    test_behavior::ClaudeLikeAutoBehavior,
};
use acp_provider_adapters::{AntigravityAcpBehavior, StandardAcpBehavior};
use session_event_model::{PromptContent, ProviderSubmission};

/// The scripted ACP peer supports a mode hint at fork/load time, a fallback
/// for bounded forks, and the same compact prompt as Antigravity.
pub(super) struct CommandPeer;
impl ProviderBehavior for CommandPeer {
    fn initialization_authentication(&self) -> ProviderInitializationAuthentication {
        StandardAcpBehavior.initialization_authentication()
    }
    fn can_reuse_setting_confirmation(
        &self,
        kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        ClaudeLikeAutoBehavior.can_reuse_setting_confirmation(kind)
    }
    fn model_metadata_source(&self) -> ModelMetadataSource {
        StandardAcpBehavior.model_metadata_source()
    }
    fn decode_model_metadata(
        &self,
        value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        StandardAcpBehavior.decode_model_metadata(value)
    }
    fn auto_permission_mode(&self) -> AutoPermissionMode {
        ClaudeLikeAutoBehavior.auto_permission_mode()
    }
    fn session_new_meta(
        &self,
        roots: &SessionWorkRoots,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        roots.router_auto.then(|| {
            serde_json::Map::from_iter([("codexRouter".into(), json!({"startMode":"auto"}))])
        })
    }
    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        StandardAcpBehavior.observe(update)
    }
    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        StandardAcpBehavior.prepare(submission)
    }
    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        AntigravityAcpBehavior.compact()
    }
}

pub(super) fn script(
    path: &std::path::Path,
    scenario: DriverScenario,
) -> crate::ExternalProviderLaunch {
    let modes = json!({"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]});
    let setup=AcpFixtureScript::new().expect_request("init","initialize",json!({"protocolVersion":1})).respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{},"delete":{},"fork":{},"additionalDirectories":{}}}}))
        .expect_recorded_request("parent","session/new",json!({}),path)
        .respond("parent",json!({"sessionId":"main-session","modes":modes}))
        .expect_request("parentMode","session/set_mode",json!({"sessionId":"main-session","modeId":"plan"}))
        .respond("parentMode",json!({}));
    // The scripted child is not loaded until its first input.
    use DriverScenario::Case;
    let steps=match scenario{
        Case(Scenario::SideKeep)=>setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session","modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}}))
            .expect_recorded_request("load","session/load",json!({"sessionId":"child-session"}),path)
            .respond("load",json!({"modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}}))
            .expect_recorded_request("prompt","session/prompt",json!({"sessionId":"child-session"}),path)
            .respond("prompt",json!({"stopReason":"end_turn"})),
        Case(Scenario::SideDispose)=>setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session","modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]}}))
            .expect_recorded_request("dispose","session/delete",json!({"sessionId":"child-session"}),path)
            .respond("dispose",json!({}))
            .wait_for_socket_signal(&path.with_extension("sock"))
            .expect_terminal_request("next","session/prompt",json!({})),
        Case(Scenario::SideQuestion { transcript }) => setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":transcript.unwrap_or("main-session")}),path)
            .respond("fork",json!({"sessionId":"child-session","modes":{"currentModeId":"bypassPermissions","availableModes":[{"id":"plan","name":"Plan"},{"id":"bypassPermissions","name":"Bypass"}]}}))
            .expect_recorded_request("mode","session/set_mode",json!({"sessionId":"child-session","modeId":"plan"}),path)
            .respond("mode",json!({}))
            .expect_recorded_request("question","session/prompt",json!({"sessionId":"child-session","prompt":[{"type":"text","text":"Why?"}]}),path)
            .send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"child-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Because."}}}}))
            .respond("question",json!({"stopReason":"end_turn"}))
            .expect_recorded_request("dispose","session/delete",json!({"sessionId":"child-session"}),path)
            .respond("dispose",json!({})),
        Case(Scenario::ForkFailure(failure))=>super::fork_reasons::script(setup,failure,path),
        Case(Scenario::ManagedFork|Scenario::ManagedCompact|Scenario::ManagedColdControl|Scenario::LoadDuringClose(_)|Scenario::ManagedLostPlacement)=>panic!("managed cases must start the SDK"),
        DriverScenario::ForkWithoutModes {archived} => super::bounded_fork::script(setup, path, archived),
        DriverScenario::Fork { transcript }=>setup.expect_recorded_request("fork","session/fork",json!({"sessionId":transcript.unwrap_or("main-session")}),path)
            .respond("fork",json!({"sessionId":"child-session","modes":{"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"},{"id":"auto","name":"Auto"}]}}))
            .expect_request("childMode","session/set_mode",json!({"sessionId":"child-session","modeId":"auto"}))
            .respond("childMode",json!({}))
            .expect_recorded_request("load","session/load",json!({"sessionId":"child-session"}),path)
            .respond("load",json!({"modes":{"currentModeId":"auto","availableModes":[{"id":"auto","name":"Auto"}]}}))
            .expect_recorded_request("prompt","session/prompt",json!({"sessionId":"child-session"}),path)
            .respond("prompt",json!({"stopReason":"end_turn"})),
        Case(Scenario::HeldFork|Scenario::LateAgent|Scenario::AgentCallerDropped)=>setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .wait_for_socket_signal(&path.with_extension("sock"))
            .respond("fork",json!({"sessionId":"child-session"}))
            .expect_terminal_request("next","session/prompt",json!({})),
        Case(Scenario::LateFork|Scenario::RegistrationCallerDropped|Scenario::DroppedLink|Scenario::OfflineCallerDropped|Scenario::ChildBindingDeadline|Scenario::BindingCallerDropped|Scenario::FinalSaveFailed|Scenario::SaveCallerDropped)=>setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session"}))
            .expect_terminal_request("next","session/prompt",json!({})),
        Case(Scenario::RefusedFork|Scenario::LostRegister)=>{
            let discard=setup
            .expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session"}))
            .expect_recorded_request("discard","session/close",json!({"sessionId":"child-session"}),path)
            ;
            if matches!(scenario,Case(Scenario::LostRegister)) {
                discard.wait_for_socket_signal(&path.with_extension("sock"))
            } else { discard }.respond_error("discard",-32602)
        },
        DriverScenario::Archive|DriverScenario::InterruptedArchive|DriverScenario::InterruptedOpenArchive|DriverScenario::RefuseClose|Case(Scenario::HeldClose)=>{
            let close=setup.expect_recorded_request("close","session/close",json!({"sessionId":"main-session"}),path)
                .wait_for_socket_signal(&path.with_extension("sock"));
            if matches!(scenario,DriverScenario::RefuseClose){close.respond_error("close",-32602)}else{close.respond("close",json!({}))}
        },
        Case(Scenario::ArchiveOffline|Scenario::LostEnd)=>setup,
        Case(scenario @ (Scenario::ForkAfterClose | Scenario::ForkAfterArchive | Scenario::ForkAfterDisconnect | Scenario::CloseDrain | Scenario::FinalSaveDropped | Scenario::FinalSaveDeadline | Scenario::RevokedArchive | Scenario::CompactRefusal | Scenario::FreshCompactWhileBusy | Scenario::NativeFork)) => super::settlement::script(setup,scenario,path),
        Case(scenario @ (Scenario::CompactFailure | Scenario::PromptTrace)) => super::compaction::script(setup, scenario, path),
    };
    steps
        .record_diagnostics(path.with_extension("error"))
        .launch()
}

/// F7: a by-id End carrying generation one will be refused by this Central.
pub(super) async fn reattach_at_seven(
    central: &collaboration_central_tokio::test_support::MachineLinkFixture,
    credentials: &tokio::sync::Mutex<CredentialsStore>,
    id: &workspace_ids::CentralSessionId,
) {
    let mut credentials = credentials.lock().await;
    let row = credentials
        .lookup_session_credential_by_central_id(id)
        .await
        .unwrap()
        .unwrap();
    let sealed = row.sealed_secret().to_vec();
    let write = SessionCredentialWrite::new(
        row.central_session_id,
        row.machine_id,
        row.organization_id,
        row.enrollment_id,
        row.workspace_id,
        row.agent_program,
        row.endpoint_service_id,
        row.endpoint_id,
        row.agent_session_id,
        sealed,
    )
    .unwrap()
    .with_attachment_generation(7)
    .unwrap();
    let batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE actor_machine_sessions SET attachment_generation=7 WHERE central_session_id=?",
                args: vec![SqlValue::Text(id.as_str().to_owned())],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    let result = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .run_batch(batch)
        .await
        .unwrap();
    assert!(matches!(
        result,
        central_storage::BatchOutcome::Applied { .. }
    ));
    credentials
        .upsert_authorized_session_credential(&write, row.updated_at)
        .await
        .unwrap();
}

use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio::sync::Mutex;

pub(super) use crate::provider_test_support::enroll_session_mac as enroll;

pub(super) async fn create_parent(
    supervisor: &crate::ExternalProviderSupervisor,
    endpoint: collaboration_protocol::EndpointRef,
    root: &std::path::Path,
    operator: &ProviderIdentity,
    workspace_id: &collaboration_protocol::WorkspaceId,
) -> SessionRef {
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    let parent_op =
        OperationId::try_from("019c0000-0000-7000-8000-00000000b001".to_owned()).expect("op");
    std::fs::create_dir(root.join("additional")).unwrap();
    let parent_req = ConversationCreateRequest {
        session_kind: None,
        operation_id: parent_op.clone(),
        endpoint,
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(root.display().to_string())
            .expect("cwd"),
        created_by: operator.clone(),
        approver: operator.clone(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: vec![
            root.join("additional")
                .display()
                .to_string()
                .try_into()
                .unwrap(),
        ],

        target_machine_id: None,
        full_access_approval_id: None,
    };

    let admitted_parent = supervisor
        .services
        .central_start_admission
        .get()
        .expect("registrar")
        .admit_fixture_start(
            parent_req,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(workspace_id.clone()),
            },
        )
        .unwrap_or_else(|error| panic!("admit parent: {}", error.message()));
    supervisor
        .create_admitted(admitted_parent)
        .await
        .expect("create parent");
    let parent_wait = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: parent_op,
            timeout_seconds: 15.try_into().expect("timeout"),
        })
        .await
        .expect("wait parent");
    match parent_wait.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => panic!("expected parent Created settlement, got {other:?}"),
    }
}

pub(super) async fn reopen_after_erasure(
    root: &std::path::Path,
    store: &Mutex<ProviderOperationStore>,
    credentials: &Mutex<CredentialsStore>,
    target: &SessionRef,
    id: &workspace_ids::CentralSessionId,
) {
    let mut store = store.lock().await;
    let mut credentials = credentials.lock().await;
    let reopened = ProviderOperationStore::open(&root.join("provider.sqlite"))
        .await
        .unwrap();
    std::mem::replace(&mut *store, reopened)
        .close()
        .await
        .unwrap();
    let reopened = CredentialsStore::open_in_directory(root).await.unwrap();
    std::mem::replace(&mut *credentials, reopened)
        .close()
        .await
        .unwrap();
    assert!(matches!(
        store.provider_registration_state(target).await.unwrap(),
        Some(ProviderRegistrationState::Registered { .. })
    ));
    assert!(
        credentials
            .lookup_session_credential_by_central_id(id)
            .await
            .unwrap()
            .is_none()
    );
}

pub(super) async fn recover_archive(
    registrar: &switchboard_session_registration::ProviderSessionRegistration,
    status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    target: &SessionRef,
) {
    let tasks = tokio_util::task::TaskTracker::new();
    let stop = tokio_util::sync::CancellationToken::new();
    let (closed, mut receive) = tokio::sync::mpsc::unbounded_channel();
    registrar
        .start_reconciliation(
            status,
            stop.clone(),
            &tasks,
            |failure| panic!("recovery failed: {failure:?}"),
            move |session| {
                closed.send(session).unwrap();
                std::future::ready(())
            },
        )
        .await
        .unwrap();
    assert_eq!(receive.recv().await.as_ref(), Some(target));
    stop.cancel();
    tasks.close();
    tasks.wait().await;
}

pub(super) fn frames(capture_path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(capture_path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>()
}

pub(super) async fn prompt_fork(
    capture_path: &std::path::Path,
    service: &switchboard_session_command_service::SessionCommandService,
    driver: &switchboard_session_ports::VerifiedReadPrincipal,
    mut prompt: switchboard_session_calls::CommandRequest,
    child: workspace_ids::SessionId,
) {
    use switchboard_session_calls::{CommandEnding as Ending, CommandResponse};
    use switchboard_session_ports::SessionCommandPort;
    let frames = || frames(capture_path);
    let wire = frames();
    assert_eq!(wire.len(), 2);
    let tokens = |i: usize| {
        wire[i]["params"]["mcpServers"][0]["headers"][0]["value"]
            .as_str()
            .unwrap()
    };
    assert!(tokens(0) != tokens(1));
    prompt.address.session_id = child;
    let CommandResponse::Answered { ending: placed, .. } =
        service.submit_command(driver, prompt).await
    else {
        panic!("child prompt refused");
    };
    let restored = frames();
    for frame in [&restored[1], &restored[2]] {
        assert_eq!(frame["params"]["_meta"]["codexRouter"]["startMode"], "auto");
        assert!(
            frame["params"]["additionalDirectories"]
                .as_array()
                .is_some_and(|paths| paths
                    .iter()
                    .any(|path| path.as_str().is_some_and(|p| p.ends_with("/additional"))))
        );
    }
    assert!(
        restored[2]["params"]["mcpServers"][0]["headers"][0]["value"]
            .as_str()
            .is_some_and(|value| !value.is_empty() && value != tokens(0))
    );
    assert!(matches!(placed, Ending::Started { .. }), "{placed:?}");
    assert_eq!(
        frames()
            .iter()
            .filter(|f| f["method"] == "session/prompt")
            .count(),
        1
    );
}
