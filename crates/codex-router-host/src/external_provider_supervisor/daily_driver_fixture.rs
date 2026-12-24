use super::Scenario;
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use serde_json::json;
use switchboard_credentials_store::{CredentialsStore, SessionCredentialWrite};

pub(super) fn script(path: &std::path::Path, scenario: Scenario) -> crate::ExternalProviderLaunch {
    let modes = json!({"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"}]});
    let setup=AcpFixtureScript::new().expect_request("init","initialize",json!({"protocolVersion":1})).respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{},"fork":{},"additionalDirectories":{}}}}))
        .expect_recorded_request("parent","session/new",json!({}),path)
        .respond("parent",json!({"sessionId":"main-session","modes":modes}))
        .expect_request("parentMode","session/set_mode",json!({"sessionId":"main-session","modeId":"plan"}))
        .respond("parentMode",json!({}));
    // The scripted child is not loaded until its first input.
    let steps=match scenario{
        Scenario::Fork=>setup.expect_recorded_request("fork","session/fork",json!({"sessionId":"main-session"}),path)
            .respond("fork",json!({"sessionId":"child-session"}))
            .expect_recorded_request("load","session/load",json!({"sessionId":"child-session"}),path)
            .respond("load",json!({"modes":{"currentModeId":"auto","availableModes":[{"id":"auto","name":"Auto"}]}}))
            .expect_recorded_request("prompt","session/prompt",json!({"sessionId":"child-session"}),path)
            .respond("prompt",json!({"stopReason":"end_turn"})),
        Scenario::Archive|Scenario::RefuseClose=>{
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
            .respond("close",json!({})),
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
