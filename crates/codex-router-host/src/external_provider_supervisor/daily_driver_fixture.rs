use super::Scenario;
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use serde_json::json;
use std::sync::Arc;
use switchboard_credentials_store::{CredentialsStore, SessionCredentialWrite};
use switchboard_message_system::test_support::{
    EnrolledFixtureMac, KnownRecipient, RunningFixtureMac,
};

pub(super) fn script(path: &std::path::Path, scenario: Scenario) -> crate::ExternalProviderLaunch {
    let modes = json!({"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]});
    let setup=AcpFixtureScript::new().expect_request("init","initialize",json!({"protocolVersion":1})).respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{},"fork":{},"additionalDirectories":{}}}}))
        .expect_recorded_request("parent","session/new",json!({}),path)
        .respond("parent",json!({"sessionId":"main-session","modes":modes}))
        .expect_request("parentMode","session/set_mode",json!({"sessionId":"main-session","modeId":"plan"}))
        .respond("parentMode",json!({}));
    // The scripted child is not loaded until its first input.
    let steps=match scenario{
        Scenario::ManagedFork|Scenario::ManagedCompact=>setup,
        Scenario::Fork=>setup.expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session","modes":modes}))
            .expect_request("childMode","session/set_mode",json!({"sessionId":"child-session","modeId":"auto"}))
            .respond("childMode",json!({}))
            .expect_recorded_request("load","session/load",json!({"sessionId":"child-session"}),path)
            .respond("load",json!({"modes":{"currentModeId":"auto","availableModes":[{"id":"auto","name":"Auto"}]}}))
            .expect_recorded_request("prompt","session/prompt",json!({"sessionId":"child-session"}),path)
            .respond("prompt",json!({"stopReason":"end_turn"})),
        Scenario::HeldFork|Scenario::LateAgent=>{
            let waiting=setup.expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
                .wait_for_socket_signal(&path.with_extension("sock"));
            if matches!(scenario, Scenario::HeldFork) { waiting.respond_error("fork",-32602) } else {
                waiting.respond("fork",json!({"sessionId":"child-session"}))
                    .expect_recorded_request("discard","session/close",json!({"sessionId":"child-session"}),path)
                    .wait_for_socket_signal(&path.with_extension("sock"))
                    .respond_error("discard",-32602)
            }
        },
        Scenario::LateFork|Scenario::RefusedFork|Scenario::DroppedLink|Scenario::LostRegister|Scenario::ChildBindingDeadline|Scenario::FinalSaveFailed=>setup.expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session"}))
            .expect_recorded_request("discard","session/close",json!({"sessionId":"child-session"}),path)
            .wait_for_socket_signal(&path.with_extension("sock"))
            .respond_error("discard",-32602),
        Scenario::Archive|Scenario::InterruptedArchive|Scenario::RefuseClose|Scenario::HeldClose|Scenario::ArchiveOffline|Scenario::LostEnd=>{
            let close=setup.expect_recorded_request("close","session/close",json!({"sessionId":"main-session"}),path)
                .wait_for_socket_signal(&path.with_extension("sock"));
            if matches!(scenario,Scenario::RefuseClose){close.respond_error("close",-32602)}else{close.respond("close",json!({}))}
        },
        Scenario::Side=>setup.expect_recorded_request("side","session/new",json!({}),path)
            .respond("side",json!({"sessionId":"private-session","modes":modes}))
            .expect_request("plan","session/set_mode",json!({"modeId":"plan","sessionId":"private-session"})).respond("plan",json!({}))
            .expect_request("ask","session/prompt",json!({"sessionId":"private-session"}))
            .send(json!({"jsonrpc":"2.0","id":"side-permission","method":"session/request_permission",
                "params":{"sessionId":"private-session","toolCall":{"toolCallId":"side-write","title":"Write file","kind":"edit"},
                    "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}))
            .expect_message(json!({"jsonrpc":"2.0","id":"side-permission","error":{"code":-32601}}))
            .send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"private-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Private reply"}}}}))
            .respond("ask",json!({"stopReason":"end_turn"}))
            .expect_recorded_request("close","session/close",json!({"sessionId":"private-session"}),path)
            .wait_for_socket_signal(&path.with_extension("sock"))
            .respond("close",json!({})),
        Scenario::ForkAfterClose | Scenario::ForkAfterDisconnect | Scenario::CloseDrain | Scenario::FinalSaveDropped | Scenario::FinalSaveDeadline | Scenario::RevokedArchive | Scenario::CompactRefusal | Scenario::NativeFork => super::settlement::script(setup,scenario,path),
        _ => super::side_cases::script(setup, scenario, path),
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

/// A native parent is registered and readable. The external provider must
/// never receive a side-session request for a different endpoint.
pub(super) async fn native_side_refusal(
    supervisor: &crate::ExternalProviderSupervisor,
    directory: &switchboard_session_registration::StoredSessionReadDirectory,
    writer: &switchboard_session_events::SessionLogWriter,
    service: &switchboard_session_command_service::SessionCommandService,
    driver: &switchboard_session_ports::VerifiedReadPrincipal,
    mut request: switchboard_session_calls::CommandRequest,
) {
    use collaboration_protocol::{
        ConversationCreateRequest, OperationId, ProviderRequestedSettings,
    };
    use switchboard_session_calls::{CommandEnding, CommandRefusalCode, CommandResponse};
    use switchboard_session_ports::SessionCommandPort;
    use switchboard_session_read_service::ReadSessionDirectory;
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
    let mut record = directory
        .saved_session(&request.address.session_id)
        .await
        .unwrap();
    let id: workspace_ids::SessionId = "native-parent".parse().unwrap();
    record.target.endpoint.endpoint_id = "codex-local".to_string().try_into().unwrap();
    record.target.session_id = id.as_str().to_string().try_into().unwrap();
    record.resume.requested_mode = Some("auto".into());
    let target = record.target.clone();
    let start = ConversationCreateRequest {
        operation_id: OperationId::generate(),
        endpoint: target.endpoint.clone(),
        generation: None,
        working_directory: record.working_directory.clone(),
        created_by: record.created_by.clone(),
        approver: record.approver.clone(),
        requested_policy: record.requested_policy.clone(),
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".into()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    };
    let workspace = super::SESSION_WORKSPACE
        .parse::<workspace_ids::WorkspaceId>()
        .unwrap();
    let registrar = supervisor.registration_slot();
    let registrar = registrar.get().unwrap();
    let admitted = registrar
        .admit_fixture_start(
            start,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(workspace.clone()),
            },
        )
        .unwrap();
    let (_, registration) = registrar.prepare_start(admitted).await.unwrap();
    registration
        .with_record(move |_, _| record)
        .register_opening(target.clone(), &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    let key = directory.locate(&id).await.unwrap().log_key;
    let central = registrar
        .registered_central_session_id(&target)
        .await
        .unwrap()
        .unwrap();
    writer
        .ensure_session(&switchboard_session_log::SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: Some(id.to_string()),
        })
        .await
        .unwrap();
    writer
        .bind_registration(&key, &central, Some(&workspace))
        .await
        .unwrap();
    request.address.session_id = id;
    request.request_id = writer.mint_event_id().as_str().parse().unwrap();
    let answer = service.submit_command(driver, request).await;
    assert!(
        matches!(
            answer,
            CommandResponse::Answered {
                ending: CommandEnding::Refused {
                    reason: CommandRefusalCode::SideChatUnsupported,
                    ..
                },
                ..
            }
        ),
        "{answer:?}"
    );
}

use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};
use tokio::sync::Mutex;

pub(super) async fn enroll(
    clock: &Arc<router_clock::ManualClock>,
) -> (MachineLinkFixture, EnrolledFixtureMac, RunningFixtureMac) {
    let central = start_session_link_fixture(clock.clone())
        .await
        .expect("central fixture");
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "daily-commands",
        clock.clone(),
        central.organization_id.as_str().parse().expect("org id"),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf99")
                .await
                .expect("grant machine");
            (
                enrollment.parse().expect("enrollment id"),
                switchboard_machine_enrollment::SecretValue::new(token).expect("secret"),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .expect("allow session workspace");
    let dial = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .expect("loopback dial address");
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;

    (central, enrolled, mac)
}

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

pub(super) async fn assert_given_up(
    central: &collaboration_central_tokio::test_support::MachineLinkFixture,
    store: &Mutex<ProviderOperationStore>,
    credentials: &Mutex<CredentialsStore>,
    child: &SessionRef,
    id: &workspace_ids::CentralSessionId,
) {
    let rows = central.host.central(&central.organization_id).await.unwrap().runtime()
        .statement_host().read(Statement {
            sql: "SELECT session_state, settled_cause FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![SqlValue::Text(id.as_str().to_owned())],
        }).await.unwrap().rows;
    assert_eq!(
        rows,
        vec![vec![
            SqlValue::Text("ended".into()),
            SqlValue::Text("given_up".into())
        ]]
    );
    let mut store = store.lock().await;
    assert!(
        matches!(store.provider_registration_state(child).await.unwrap(),
        Some(ProviderRegistrationState::Ended {
            ending: ProviderSessionEnding::Settled {
                central_session_id, settlement: StoredSessionSettlement::Ended {
                    cause: StoredEndCause::GivenUp {}, ..
                },
            }, ..
        }) if &central_session_id == id)
    );
    let sessions = store.list_sessions(&child.endpoint).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_ne!(sessions[0].target, *child);
    assert!(
        credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(id)
            .await
            .unwrap()
            .is_none()
    );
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
