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
                working_folder: None,
                summary: None,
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
            &ProviderRegistrationAttachment {
                machine_id: enrollment.machine_id.clone(),
                enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
                organization_id: enrollment.organization_id.as_str().parse().unwrap(),
                workspace_id: SESSION_WORKSPACE.parse().unwrap(),
            },
            &ProviderRegistrationLaunch {
                central_grant_origin: false,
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
