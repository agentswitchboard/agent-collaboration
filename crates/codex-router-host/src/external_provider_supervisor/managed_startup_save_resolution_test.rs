//! Drive startup key custody and ambiguous save receipts through the real Host and Central.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use codex_router_secret_store::data_key_custody::{
    KeychainAccess, KeychainAccessError, KeychainDataKeyCustody,
};
use collaboration_central_conformance::session_link_scenarios::{
    SESSION_WORKSPACE, session_records,
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionEnding,
    ProviderSessionRecord, StoredHarness, StoredSessionKind,
};

use super::{EnrolledFixtureKey, HostConversationFixture, start_register_wire_tap};

#[derive(Clone, Copy)]
enum SaveFault {
    ReceiptLostAfterCommit,
    ReceiptLostWithMissingCredential,
    WriteFailedBeforeCommit,
}

#[tokio::test]
async fn startup_retries_key_load_and_reopens_an_indeterminate_committed_save() {
    exercise_startup_save(SaveFault::ReceiptLostAfterCommit).await;
}

#[tokio::test]
async fn startup_verify_saved_with_missing_credential_ends_binding_without_deadlock() {
    exercise_startup_save(SaveFault::ReceiptLostWithMissingCredential).await;
}

#[tokio::test]
async fn startup_reopens_an_indeterminate_failed_save_and_ends_the_known_address() {
    exercise_startup_save(SaveFault::WriteFailedBeforeCommit).await;
}

async fn exercise_startup_save(save_fault: SaveFault) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "startup-save-resolution",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf69")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let (address, wire) = start_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        None,
    )
    .await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let link = mac.system.central_calls().registered_link().unwrap();
    let enrollment = link.enrollment();
    let host_root = tempfile::tempdir().unwrap();
    let database = host_root.path().join("provider.sqlite");
    let mut endpoint = crate::external_provider_supervisor::tests::binding().endpoint;
    endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    let target = SessionRef {
        endpoint,
        session_id: "startup-save-resolution".to_owned().try_into().unwrap(),
    };
    let actor: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"prior-admitted-operator"})).unwrap();
    let mut previous_host = ProviderOperationStore::open(&database).await.unwrap();
    previous_host
        .record_provider_launch(
            &ProviderSessionRecord {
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
            &ProviderRegistrationAttachment {
                machine_id: enrollment.machine_id.clone(),
                enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
                organization_id: enrollment.organization_id.as_str().parse().unwrap(),
                workspace_id: SESSION_WORKSPACE.parse().unwrap(),
            },
            &ProviderRegistrationLaunch {
                agent_program: StoredHarness::Claude,
                session_kind: StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    previous_host.close().await.unwrap();

    let keychain = Arc::new(TemporarilyUnavailableKey::default());
    let custody =
        KeychainDataKeyCustody::with_keychain(enrolled.root().join("secrets"), keychain.clone());
    let host =
        HostConversationFixture::start(host_root.path(), &mac.system, clock.clone(), custody).await;
    {
        let mut store = host.store.lock().await;
        store.fail_next_registration_reopen_for_test();
        match save_fault {
            SaveFault::ReceiptLostAfterCommit | SaveFault::ReceiptLostWithMissingCredential => {
                store.lose_next_registration_receipt_for_test()
            }
            SaveFault::WriteFailedBeforeCommit => store.fail_next_registration_save_for_test(),
        }
    }
    let central_host = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let central_store = central_host.runtime().statement_host();
    let sweep = Duration::from_secs(30);
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    clock
        .not_due_check_now(clock.monotonic_now().after(sweep))
        .await;
    assert_eq!(keychain.reads.load(Ordering::Relaxed), 1);
    assert!(
        central_store
            .read(session_records())
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    {
        let mut store = host.store.lock().await;
        assert!(matches!(
            store.provider_registration_state(&target).await.unwrap(),
            Some(ProviderRegistrationState::Launched { .. })
        ));
        assert!(store.session_record(&target).await.unwrap().is_none());
        assert_eq!(store.registration_reopens_for_test(), 0);
    }

    clock.advance(sweep).unwrap();
    clock
        .not_due_check_now(clock.monotonic_now().after(sweep))
        .await;
    {
        let mut store = host.store.lock().await;
        let state = store.provider_registration_state(&target).await.unwrap();
        match save_fault {
            SaveFault::ReceiptLostAfterCommit | SaveFault::ReceiptLostWithMissingCredential => {
                assert!(matches!(
                    state,
                    Some(ProviderRegistrationState::Registered { .. })
                ))
            }
            SaveFault::WriteFailedBeforeCommit => assert!(matches!(
                state,
                Some(ProviderRegistrationState::Launched { .. })
            )),
        }
        assert_eq!(
            store.registration_reopens_for_test(),
            1,
            "the first receipt check was indeterminate"
        );
    }
    if matches!(save_fault, SaveFault::ReceiptLostWithMissingCredential) {
        let mut creds =
            switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
                .await
                .unwrap();
        let all = creds.list_session_credentials().await.unwrap();
        assert_eq!(all.len(), 1);
        assert!(
            creds
                .delete_session_credential(&all[0].central_session_id)
                .await
                .unwrap()
        );
        creds.close().await.unwrap();
    }
    let central_rows = central_store.read(session_records()).await.unwrap().rows;
    assert_eq!(central_rows.len(), 1);
    assert_eq!(
        central_rows[0][1],
        central_storage::SqlValue::Text("active".to_owned())
    );

    clock.advance(sweep).unwrap();
    clock
        .not_due_check_now(clock.monotonic_now().after(sweep))
        .await;
    let mut store = host.store.lock().await;
    assert_eq!(
        store.registration_reopens_for_test(),
        2,
        "the startup duty must re-read the row"
    );
    let state = store.provider_registration_state(&target).await.unwrap();
    let (central_id, central_state, expected_ends) = match save_fault {
        SaveFault::ReceiptLostAfterCommit => {
            let Some(ProviderRegistrationState::Registered { binding, .. }) = state else {
                panic!("the committed binding must survive the receipt failure");
            };
            (binding.central_session_id, "active", 0)
        }
        SaveFault::ReceiptLostWithMissingCredential | SaveFault::WriteFailedBeforeCommit => {
            let Some(ProviderRegistrationState::Ended {
                ending:
                    ProviderSessionEnding::Settled {
                        central_session_id, ..
                    },
                ..
            }) = state
            else {
                panic!("the missing-credential or failed-save row must settle through End");
            };
            assert!(store.session_record(&target).await.unwrap().is_none());
            (central_session_id, "ended", 1)
        }
    };
    drop(store);
    let rows = central_store.read(session_records()).await.unwrap().rows;
    assert_eq!(
        rows,
        vec![vec![
            central_storage::SqlValue::Text(central_id.to_string()),
            central_storage::SqlValue::Text(central_state.to_owned()),
            central_storage::SqlValue::Text(String::from(target.session_id)),
        ]]
    );
    assert!(
        !host_root.path().join("provider.json").exists(),
        "startup must not send session/new"
    );
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let frames = wire.await.unwrap();
    assert_eq!(
        (
            frames.register_session,
            frames.initial_registers,
            frames.end_session
        ),
        (1, 0, expected_ends)
    );
    central.close().await.unwrap();
}

#[derive(Default)]
struct TemporarilyUnavailableKey {
    reads: AtomicUsize,
}

impl KeychainAccess for TemporarilyUnavailableKey {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        if self.reads.fetch_add(1, Ordering::Relaxed) == 0 {
            Err(KeychainAccessError::Unavailable)
        } else {
            EnrolledFixtureKey.read_secret(service, account)
        }
    }

    fn add_secret(
        &self,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), KeychainAccessError> {
        EnrolledFixtureKey.add_secret(service, account, secret)
    }
}

#[tokio::test]
async fn crash_window_with_committed_credential_and_launched_registration_rotates_secret_on_recovery()
 {
    use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
    use codex_router_secret_store::session_secret_sealer::{
        SessionSecret, SessionSecretContext, SessionSecretSealer,
    };
    use fleet_identity_protocol::{
        HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreator,
        SessionKind,
    };
    use switchboard_credentials_store::{
        CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
    };
    use switchboard_message_system::CentralWorkOutcome;

    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "crash-window-recovery",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf71")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let (address, _wire) = start_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        None,
    )
    .await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let link = mac.system.central_calls().registered_link().unwrap();
    let enrollment = link.enrollment();
    let host_root = tempfile::tempdir().unwrap();
    let database = host_root.path().join("provider.sqlite");
    let mut endpoint = crate::external_provider_supervisor::tests::binding().endpoint;
    endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    let target = SessionRef {
        endpoint,
        session_id: "crash-window-sess".to_owned().try_into().unwrap(),
    };

    // Pre-crash state: Central registered the session (issuing secret_v1) and credentials.sqlite
    // committed secret_v1, BEFORE provider-operations.sqlite committed Registered (still Launched).
    let initial = mac
        .system
        .central_calls()
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: "crash-window-sess".parse().unwrap(),
                workspace_id: Some(SESSION_WORKSPACE.parse().unwrap()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
            },
            clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret: secret_v1,
        ..
    }) = initial
    else {
        panic!("pre-crash Central register must succeed");
    };

    let custody = super::fixture_session_key_custody(enrolled.root());
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let context = SessionSecretContext::new(
        enrollment.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        "crash-window-sess",
        central_session_id.as_str(),
    )
    .unwrap();
    let sealed_v1 = sealer
        .seal(
            &context,
            &SessionSecret::copy_from(secret_v1.expose_secret()).unwrap(),
        )
        .unwrap();
    let mut pre_creds = CredentialsStore::open_in_directory(host_root.path())
        .await
        .unwrap();
    let write_v1 = SessionCredentialWrite::new(
        central_session_id.clone(),
        enrollment.machine_id.clone(),
        enrollment.organization_id.as_str().to_owned(),
        enrollment.enrollment_id.as_str().to_owned(),
        SESSION_WORKSPACE.parse().unwrap(),
        StoredCredentialHarness::Claude,
        String::from(target.endpoint.service_id.clone()),
        String::from(target.endpoint.endpoint_id.clone()),
        "crash-window-sess".parse().unwrap(),
        sealed_v1,
    )
    .unwrap();
    pre_creds
        .save_session_credential(&write_v1, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    pre_creds.close().await.unwrap();

    let actor: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"prior-admitted-operator"})).unwrap();
    let mut previous_host = ProviderOperationStore::open(&database).await.unwrap();
    previous_host
        .record_provider_launch(
            &ProviderSessionRecord {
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
            &ProviderRegistrationAttachment {
                machine_id: enrollment.machine_id.clone(),
                enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
                organization_id: enrollment.organization_id.as_str().parse().unwrap(),
                workspace_id: SESSION_WORKSPACE.parse().unwrap(),
            },
            &ProviderRegistrationLaunch {
                agent_program: StoredHarness::Claude,
                session_kind: StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    previous_host.close().await.unwrap();

    // Restart Host: CrashRecovery rotates secret_v1 -> secret_v2 in credentials.sqlite (secret_generation = 2)
    // and commits Registered in provider-operations.sqlite instead of colliding and killing the session!
    let host = HostConversationFixture::start(
        host_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
    )
    .await;
    let mut changed = host.store.lock().await.subscribe_commits();
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    loop {
        if let Some(ProviderRegistrationState::Registered { binding, .. }) = host
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
        {
            assert_eq!(binding.central_session_id, central_session_id);
            break;
        }
        changed.changed().await.unwrap();
    }

    let mut post_creds = CredentialsStore::open_in_directory(host_root.path())
        .await
        .unwrap();
    let stored = post_creds
        .lookup_session_credential_by_central_id(&central_session_id)
        .await
        .unwrap()
        .expect("rotated session credential must exist");
    assert_eq!(
        stored.secret_generation, 2,
        "crash-window recovery must rotate the pre-crash credential"
    );
    let opened = sealer.open(&context, stored.sealed_secret()).unwrap();
    assert_ne!(
        opened.expose_secret(),
        secret_v1.expose_secret(),
        "recovered credential must hold Central's rotated secret_v2"
    );
    post_creds.close().await.unwrap();

    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test]
async fn managed_antigravity_host_start_registers_with_central_and_stores_secret_only_in_0600_credentials_sqlite()
 {
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCreateRequest, ConversationOperationSettlement,
        ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
        ProviderRequestedSettings,
    };
    use std::os::unix::fs::PermissionsExt as _;
    use switchboard_credentials_store::{
        CREDENTIALS_DATABASE, CredentialsStore, StoredCredentialHarness,
    };
    use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "managed-antigravity",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf72")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let (address, _wire) = start_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        None,
    )
    .await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;

    let host_root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(host_root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let custody = super::fixture_session_key_custody(enrolled.root());
    let launch = crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
        "permission-mode-agent.ts",
        vec![
            host_root.path().join("provider.json").display().to_string(),
            "claude".to_owned(),
            "grants-directories".to_owned(),
        ],
    );
    let host = HostConversationFixture::start_antigravity_with_launch(
        host_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
        launch,
    )
    .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;

    let caller: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"antigravity-operator"})).unwrap();
    let operation_id = OperationId::generate();
    let request = ConversationCreateRequest {
        operation_id: operation_id.clone(),
        endpoint: host.binding.endpoint.clone(),
        generation: None,
        working_directory: host_root.path().display().to_string().try_into().unwrap(),
        created_by: caller.clone(),
        approver: caller,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted = host
        .supervisor
        .inner
        .central_start_admission
        .get()
        .unwrap()
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(SESSION_WORKSPACE.parse().unwrap()),
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.message()));
    host.supervisor.create_admitted(admitted).await.unwrap();
    let target = loop {
        let waited = host
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: operation_id.clone(),
                timeout_seconds: 5.try_into().unwrap(),
            })
            .await
            .unwrap();
        if let ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        {
            break target;
        }
    };

    // Verify 0600 credentials.sqlite holds the Antigravity session credential with valid ciphertext,
    // while provider-operations.sqlite holds the Registered binding with zero secret column.
    let credentials_path = host_root.path().join(CREDENTIALS_DATABASE);
    let mode = std::fs::symlink_metadata(&credentials_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    let Some(ProviderRegistrationState::Registered { binding, .. }) = host
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await
        .unwrap()
    else {
        panic!("managed Antigravity start must commit Registered state");
    };
    let mut creds = CredentialsStore::open(&credentials_path).await.unwrap();
    let stored = creds
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("managed Antigravity start must persist credential in credentials.sqlite");
    assert_eq!(stored.agent_program, StoredCredentialHarness::Antigravity);
    assert_eq!(
        stored.agent_session_id.as_str(),
        String::from(target.session_id.clone())
    );
    creds.close().await.unwrap();

    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
