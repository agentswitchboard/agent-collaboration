//! Managed registration recovery across supervisor restarts and link replacement.

use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    approval_rpc::{ApprovalServiceTarget, ListApprovalsForSessionRpc},
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use codex_router_secret_store::session_secret_sealer::{SessionSecretContext, SessionSecretSealer};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreator,
    SessionKind,
};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_machine_enrollment::SecretValue;
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionRecord,
};
use workspace_ids::CentralSessionId;

use super::super::tests::start_cut_before_register_wire_tap;
use super::super::{
    authenticated_create_intake_fixture::endpoint_description,
    managed_workspace_tests::start_created,
};
use super::{
    HostConversationFixture, fixture_session_key_custody, read_central_session_rows,
    resume_central_after_backoff,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, MessageContent, MessageDelivery,
    NativeSessionScope, NativeSessionSource, NativeSessionView, OperationId,
    ProviderSessionListParams,
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

#[tokio::test]
async fn host_retries_startup_recovery_when_the_selected_carrier_retires_before_register() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let mut central = start_session_link_fixture(clock.clone()).await.unwrap();
    let upstream = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-startup-link-loss",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf63")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    // Hold the tap's manual-cut sender open and unused. Central itself closes
    // the upstream connection, while the tap records each physical carrier.
    let (tap, _manual_cut) =
        start_cut_before_register_wire_tap(upstream, central.organization_id.as_str()).await;
    let mac = enrolled
        .start(
            tap.address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let calls = mac.system.central_calls();
    let original_link = calls.registered_link().unwrap();
    let enrollment = original_link.enrollment();
    let workspace: workspace_ids::WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
    let agent_id = "startup-recovery-interrupted-before-register";
    // Recreate a previous Host that committed Initial at Central and left just
    // the Launched row locally. Central still allows CrashRecovery rotation.
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret: old_secret,
    }) = calls
        .call_on::<RegisterFleetSessionRpc>(
            &original_link,
            enrollment.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: agent_id.parse().unwrap(),
                workspace_id: Some(workspace.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await
    else {
        panic!("the previous Host's Register must have committed");
    };
    assert_eq!(address.machine_id, enrollment.machine_id);
    assert_eq!(address.session_id.as_str(), agent_id);
    let before_central_rows = read_central_session_rows(&central).await;
    let old_hash = read_secret_hash(&central, &central_session_id).await;

    let host_root = tempfile::tempdir().unwrap();
    let database = host_root.path().join("provider.sqlite");
    let mut endpoint = crate::external_provider_supervisor::tests::binding().endpoint;
    endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    let target = SessionRef {
        endpoint,
        session_id: agent_id.to_owned().try_into().unwrap(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: workspace,
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: switchboard_session_store_contracts::StoredHarness::Claude,
        session_kind: switchboard_session_store_contracts::StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    let actor: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId": "prior-admitted-operator"})).unwrap();
    let mut before_restart = ProviderOperationStore::open(&database).await.unwrap();
    before_restart
        .record_provider_launch(
            &ProviderSessionRecord {
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: target.clone(),
                working_directory: host_root.path().display().to_string().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: actor.clone(),
                approver: actor,
                updated_at_ms: clock.utc_now().timestamp_millis(),
                resume: Default::default(),
            },
            &attachment,
            &launch,
        )
        .await
        .unwrap();
    before_restart.close().await.unwrap();

    let custody = fixture_session_key_custody(enrolled.root());
    let host = HostConversationFixture::start(
        host_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
    )
    .await;
    let (selected, release) = host
        .supervisor
        .services
        .central_start_admission
        .get()
        .unwrap()
        .hold_before_recovery_register_for_test();
    let mut committed = host.store.lock().await.subscribe_commits();
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    tokio::time::timeout(Duration::from_secs(10), selected)
        .await
        .expect("Host must select the startup row before Register admission")
        .unwrap();

    central.interrupt_link().await.unwrap();
    let retired_frames = tokio::time::timeout(Duration::from_secs(10), tap.old_carrier_closed)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired_frames.register_run, 1);
    assert_eq!(
        retired_frames.register_session, 1,
        "only the seeded Initial crossed the old carrier"
    );
    assert_eq!(retired_frames.initial_registers, 1);
    assert_eq!(retired_frames.end_session, 0);
    let mut status = mac.system.status();
    tokio::time::timeout(
        Duration::from_secs(10),
        status.wait_for(|observation| observation.status != MessageSystemStatus::Connected),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(calls.registered_link().is_err());
    release.send(()).unwrap();
    assert_eq!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Launched {
            attachment: attachment.clone(),
            launch
        })
    );
    assert!(
        host.store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        read_central_session_rows(&central).await,
        before_central_rows
    );
    assert_eq!(
        read_secret_hash(&central, &central_session_id).await,
        old_hash
    );

    resume_central_after_backoff(&mut central, &clock).await;
    tokio::time::timeout(Duration::from_secs(10), tap.second_registered)
        .await
        .unwrap()
        .unwrap();
    let fresh_link = tokio::time::timeout(
        Duration::from_secs(10),
        calls.next_registered_link(Some(&original_link)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_ne!(fresh_link, original_link);
    assert_eq!(fresh_link.enrollment(), enrollment);

    let binding = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(ProviderRegistrationState::Registered {
                attachment: saved,
                binding,
            }) = host
                .store
                .lock()
                .await
                .provider_registration_state(&target)
                .await
                .unwrap()
            {
                assert_eq!(saved, attachment);
                break binding;
            }
            committed.changed().await.unwrap();
        }
    })
    .await
    .expect("the original startup row must recover after the untouched Register");
    assert_eq!(binding.central_session_id, central_session_id);
    let context = SessionSecretContext::new(
        enrollment.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        agent_id,
        central_session_id.as_str(),
    )
    .unwrap();
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .unwrap();
    let stored_cred = credentials
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("rotated session credential must exist in credentials.sqlite");
    let rotated = sealer.open(&context, stored_cred.sealed_secret()).unwrap();
    credentials.close().await.unwrap();
    assert!(rotated.expose_secret() != old_secret.expose_secret());
    assert_ne!(
        read_secret_hash(&central, &central_session_id).await,
        old_hash
    );
    let proof = calls
        .call_on::<ListApprovalsForSessionRpc>(
            &fresh_link,
            ApprovalServiceTarget {
                organization_id: enrollment.organization_id.clone(),
            },
            serde_json::from_value(serde_json::json!({
                "sessionId": &central_session_id,
                "secret": rotated.expose_secret(),
                "input": {"cursor": null},
            }))
            .unwrap(),
            clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    assert!(
        matches!(proof, CentralWorkOutcome::Answered(_)),
        "the sealed secret must authenticate on Central"
    );

    host.supervisor.shutdown().await.unwrap();
    drop(host);
    assert!(
        !host_root.path().join("provider.json").exists(),
        "recovery relaunched the provider session"
    );
    let mut reopened = ProviderOperationStore::open(&database).await.unwrap();
    assert_eq!(
        reopened.provider_registration_state(&target).await.unwrap(),
        Some(ProviderRegistrationState::Registered {
            attachment,
            binding
        })
    );
    reopened.close().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let (_, fresh_frames) = tap.counts.await.unwrap();
    assert_eq!(fresh_frames.register_run, 1);
    assert_eq!(fresh_frames.register_session, 1);
    assert_eq!(
        fresh_frames.initial_registers, 0,
        "the replacement carried CrashRecovery"
    );
    assert_eq!(fresh_frames.end_session, 0);
    central.close().await.unwrap();
}

async fn read_secret_hash(
    central: &MachineLinkFixture,
    session: &CentralSessionId,
) -> Vec<Vec<SqlValue>> {
    central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT secret_hash FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![SqlValue::Text(session.as_str().to_owned())],
        })
        .await
        .unwrap()
        .rows
}

#[tokio::test]
async fn restarted_host_lists_and_prompts_the_neighbor_of_an_incomplete_registration() {
    use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};

    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-mixed-restart",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf62")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let address = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let root = tempfile::tempdir().unwrap();
    let custody = fixture_session_key_custody(enrolled.root());
    let host =
        HostConversationFixture::start(root.path(), &mac.system, clock.clone(), custody.clone())
            .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let authority = || ProviderStartAuthority::Operator {
        workspace: OperatorWorkspaceSelection::Named(SESSION_WORKSPACE.parse().unwrap()),
    };
    let damaged = start_created(&host, root.path(), authority()).await;
    let good = start_created(&host, root.path(), authority()).await;
    assert_ne!(good, damaged);
    host.supervisor.shutdown().await.unwrap();
    drop(host);

    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.path().join("provider.sqlite")),
    )
    .await
    .unwrap();
    let changed = sqlx::query("UPDATE provider_session_records SET central_session_id=NULL WHERE target_session_id=? AND registration_phase='registered' AND central_session_id IS NOT NULL")
        .bind(String::from(damaged.session_id.clone())).execute(&mut db).await.unwrap();
    assert_eq!(changed.rows_affected(), 1);
    db.close().await.unwrap();

    let receipt = root.path().join("restarted-provider.json");
    let launch = crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
        "permission-mode-agent.ts",
        vec![
            receipt.display().to_string(),
            "claude".into(),
            "grants-directories".into(),
            "advertise-restore".into(),
            "plain-prompts".into(),
        ],
    );
    let host = HostConversationFixture::start_with_launch(
        root.path(),
        &mac.system,
        clock.clone(),
        custody,
        launch,
    )
    .await;
    let mut scope = host.store.lock().await.subscribe_read_scope_changes();
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let application = collaboration_service::ApplicationFixture::new(
        &String::from(host.binding.endpoint.service_id.clone()),
        &String::from(host.binding.generation.service_epoch.clone()),
    )
    .unwrap()
    .with_clock(clock)
    .with_endpoints(vec![endpoint_description(&host.binding)])
    .unwrap()
    .with_provider_operation_store(host.store.clone())
    .with_provider_conversation_backend(host.supervisor.clone())
    .build();
    let request = ProviderSessionListParams {
        endpoint: host.binding.endpoint.clone(),
        view: NativeSessionView::Stored,
        scope: NativeSessionScope::Any,
        source: NativeSessionSource::All,
        query: None,
        page_size: 10,
        cursor: None,
    };
    let listed = loop {
        scope.borrow_and_update();
        let page = application
            .sessions()
            .provider_session_list(
                request.clone(),
                collaboration_service::ResultByteBudget::new(1_048_576, 0),
            )
            .await
            .unwrap();
        if !page.sessions.is_empty() {
            break page;
        }
        scope.changed().await.unwrap();
    };
    assert_eq!(listed.skipped_records, None);
    assert!(listed.next_cursor.is_none());
    let [only] = listed.sessions.as_slice() else {
        panic!("expected exactly the readable neighbor")
    };
    assert_eq!(only.target(), &good);
    prompt_reopened_session(&host, only.target(), root.path()).await;
    let observed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(observed["prompts"], serde_json::json!([good.session_id]));

    drop(application);
    host.supervisor.shutdown().await.unwrap();
    drop(host);
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

async fn prompt_reopened_session(
    host: &HostConversationFixture,
    target: &SessionRef,
    root: &std::path::Path,
) {
    let caller = ProviderIdentity::try_human("admitted-workspace-operator".to_owned()).unwrap();
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 30.try_into().unwrap(),
    };
    let load = OperationId::generate();
    host.supervisor
        .load(ConversationLoadRequest {
            operation_id: load.clone(),
            target: target.clone(),
            generation: None,
            working_directory: root.display().to_string().try_into().unwrap(),
            requested_by: caller.clone(),
            approver: caller.clone(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        host.supervisor.wait(wait(load)).await.unwrap().output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded { .. }
        }
    ));
    let prompt = OperationId::generate();
    host.supervisor
        .prompt(ConversationPromptRequest {
            operation_id: prompt.clone(),
            target: target.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
            delivery: MessageDelivery::Auto,
            input_id: None,
            prompt: MessageContent::HumanUser {
                text: "After restart".to_owned().try_into().unwrap(),
            },
        })
        .await
        .unwrap();
    assert!(
        matches!(host.supervisor.wait(wait(prompt)).await.unwrap().output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted { target: returned, .. }
        } if &returned == target)
    );
}
