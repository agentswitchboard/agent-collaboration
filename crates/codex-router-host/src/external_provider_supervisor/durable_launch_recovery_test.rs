#[tokio::test]
async fn host_restarts_a_durable_launch_and_catches_up_a_central_end() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-recover",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf42")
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
    let address = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start_with_events(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            |events| events.with_session_admission_approved(Arc::new(switchboard_session_registration::SessionAdmissionPushWake::default())),
        )
        .await;
    let calls = mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let workspace: workspace_ids::WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
    let fixture_root = tempfile::tempdir().unwrap();
    let database = fixture_root.path().join("provider.sqlite");
    let endpoint = super::super::tests::binding().endpoint;
    let target = SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            ..endpoint
        },
        session_id: "durably-launched-before-restart"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    let caller: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"prior-admitted-operator"})).unwrap();
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: workspace.clone(),
    };
    let mut before_restart = ProviderOperationStore::open(&database).await.unwrap();
    before_restart
        .record_provider_launch(
            &ProviderSessionRecord {
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: target.clone(),
                working_directory: fixture_root
                    .path()
                    .display()
                    .to_string()
                    .try_into()
                    .unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: caller.clone(),
                approver: caller,
                updated_at_ms: clock.utc_now().timestamp_millis(),
                resume: Default::default(),
            },
            &attachment,
            &ProviderRegistrationLaunch {
                central_grant_origin: false,
                agent_program: switchboard_session_store_contracts::StoredHarness::Claude,
                session_kind: switchboard_session_store_contracts::StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    let old_reply = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: String::from(target.session_id.clone()).try_into().unwrap(),
                workspace_id: Some(workspace),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    }) = old_reply
    else {
        panic!("the previous Host's Register must have committed");
    };
    before_restart.close().await.unwrap();

    let custody = fixture_session_key_custody(enrolled.root());
    let host = HostConversationFixture::start(
        fixture_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
    )
    .await;
    let mut changed = host.store.lock().await.subscribe_commits();
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let binding = loop {
        if let Some(ProviderRegistrationState::Registered { binding, .. }) = host
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
        {
            break binding;
        }
        changed.changed().await.unwrap();
    };
    assert_eq!(binding.central_session_id, central_session_id);
    let sealer =
        codex_router_secret_store::session_secret_sealer::SessionSecretSealer::load(&custody)
            .await
            .unwrap();
    let context = codex_router_secret_store::session_secret_sealer::SessionSecretContext::new(
        enrolled.address.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        &String::from(target.session_id.clone()),
        central_session_id.as_str(),
    )
    .unwrap();
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(fixture_root.path())
            .await
            .unwrap();
    let stored_cred = credentials
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("recovered session credential must exist in credentials.sqlite");
    let renewed = sealer.open(&context, stored_cred.sealed_secret()).unwrap();
    credentials.close().await.unwrap();
    assert!(renewed.expose_secret() != secret.expose_secret());
    assert!(
        !fixture_root.path().join("provider.json").exists(),
        "recovery must not send session/new"
    );

    let before_end = clock.monotonic_now();
    let mut controls = calls.session_control_changes();
    let end = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: central_session_id.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { settlement, .. }) = end else {
        panic!("Central must settle the recovered session");
    };
    assert_eq!(controls.changed().await.unwrap().link(), &link);
    loop {
        if let Some(ProviderRegistrationState::Ended { ending, .. }) = host
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
        {
            assert_eq!(
                ending,
                ProviderSessionEnding::Settled {
                    central_session_id,
                    settlement: serde_json::from_value(serde_json::to_value(settlement).unwrap())
                        .unwrap(),
                }
            );
            break;
        }
        changed.changed().await.unwrap();
    }
    assert_eq!(clock.monotonic_now(),before_end);
    let archived = host
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .expect("a permanent ending preserves readable history");
    assert_eq!(
        archived.desired_state,
        switchboard_session_store_contracts::SessionDesiredState::Archived
    );
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
