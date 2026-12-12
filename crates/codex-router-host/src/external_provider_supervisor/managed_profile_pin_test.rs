async fn check_managed_pin(invalid: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let host_root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(host_root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let launch = crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
        "permission-mode-agent.ts",
        vec![
            host_root.path().join("provider.json").display().to_string(),
            "claude".to_owned(),
            "grants-directories".to_owned(),
        ],
    );

    with_profile_host(host_root.path(), launch, async |host| {
        assert_managed_launch_pin(host, host_root.path(), invalid).await;
    })
    .await;
}

async fn assert_managed_launch_pin(
    host: &HostConversationFixture,
    root: &std::path::Path,
    invalid: bool,
) {
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationOperationSettlement, ConversationOperationWaitOutput,
        ConversationOperationWaitRequest, OperationId,
    };
    use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::os::unix::fs::PermissionsExt as _;
    use switchboard_credentials_store::{
        CREDENTIALS_DATABASE, CredentialsStore, StoredCredentialHarness,
    };
    let (launched, release) = host
        .supervisor
        .hold_before_initial_register_for_test()
        .unwrap();
    let operation_id = OperationId::generate();
    let request = admitted_profile(
        host,
        root,
        operation_id.clone(),
        if invalid { "not-advertised" } else { "plan" },
    );
    host.supervisor.create_admitted(request).await.unwrap();
    let waiting = host.supervisor.wait(ConversationOperationWaitRequest {
        operation_id: operation_id.clone(),
        timeout_seconds: 5.try_into().unwrap(),
    });
    tokio::pin!(waiting);
    tokio::select! {
        paused=launched=>paused.unwrap(),
        early=&mut waiting=>panic!("start ended before the registration hold: {early:?}"),
    }
    let pool = &host.supervisor.inner.bindings[&host.binding.endpoint]
        .profile
        .as_ref()
        .unwrap()
        .pool;
    let expected = pool.accounts().next().unwrap().account_id.uuid();
    let mut reader = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(root.join("provider.sqlite"))
            .read_only(true),
    )
    .await
    .unwrap();
    let (session, pin): (String, String) = sqlx::query_as(
        "SELECT target_session_id, antigravity_account_id
         FROM provider_session_records
         WHERE registration_phase='launched' AND central_session_id IS NULL",
    )
    .fetch_one(&mut reader)
    .await
    .unwrap();
    assert_eq!(pin, expected.to_string());
    assert_eq!(pool.pin(&session).unwrap(), expected);
    assert_eq!(pool.active_reservations(), 1);
    reader.close().await.unwrap();
    release.send(()).unwrap();
    let target = if invalid {
        let failure = waiting
            .await
            .expect_err("invalid mode should leave a created session");
        assert_eq!(
            failure.kind,
            collaboration_protocol::ConversationOperationFailureKind::InvalidSetting
        );
        assert_eq!(
            failure.invalid_setting.unwrap().session_disposition,
            collaboration_protocol::InvalidSettingSessionDisposition::RemainsCreated
        );
        failure.target.unwrap()
    } else {
        let ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } = waiting.await.unwrap().output
        else {
            panic!("managed start was not settled")
        };
        target
    };
    assert_eq!(session, String::from(target.session_id.clone()));
    assert_eq!(pool.active_reservations(), 0);
    assert_eq!(
        host.store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .unwrap()
            .antigravity_account_id,
        Some(expected)
    );
    // Verify 0600 credentials.sqlite holds the Antigravity session credential with valid ciphertext,
    // while provider-operations.sqlite holds the Registered binding with zero secret column.
    let credentials_path = root.join(CREDENTIALS_DATABASE);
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
}
