#[tokio::test]
async fn mac_work_port_reaches_register_crash_recovery_end_and_ended_since() {
    let stack = JoinedRegistration::start().await;
    let request = ordinary("fixture-recovery", Some(stack.workspace.clone()));
    let link = stack.registered_link();
    let enrollment = link.enrollment();
    let record: ProviderSessionRecord = {
        use collaboration_protocol::{ProviderRequestedPolicy, RouterAccess};
        let actor = serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap();
        ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: serde_json::from_value(json!({"endpoint": {"serviceId":enrollment.machine_id,"endpointId":"claude-local"}, "sessionId":request.agent_session_id})).unwrap(),
            working_directory: "/fixture/provider-project".to_owned().try_into().unwrap(),
            created_by: actor,
            approver: serde_json::from_value(json!({"humanId": "fixture-owner"})).unwrap(),
            requested_policy: ProviderRequestedPolicy { access: RouterAccess::WriteRestricted },
            updated_at_ms: stack.clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        }
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: stack.workspace.clone(),
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: switchboard_session_store_contracts::StoredHarness::Claude,
        session_kind: switchboard_session_store_contracts::StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    assert_eq!(store.session_record(&record.target).await.unwrap(), None);
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address: registered_address,
        secret: original_secret,
    } = stack.register(request.clone()).await
    else {
        panic!("the allowed initial registration must succeed");
    };
    assert_eq!(registered_address.machine_id, enrollment.machine_id);
    assert_eq!(registered_address.session_id, request.agent_session_id);
    assert_eq!(
        stack.register(request.clone()).await,
        RegisterFleetSessionReply::AlreadyRegistered {}
    );
    // The first answer was never saved. Drive the restart input from a real
    // reopen of the Mac row, while retaining the real link fixture.
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    let Some(ProviderRegistrationState::Launched {
        attachment: reopened_attachment,
        launch: reopened_launch,
    }) = store
        .provider_registration_state(&record.target)
        .await
        .unwrap()
    else {
        panic!("the unbound launch must reopen")
    };
    assert_eq!(reopened_attachment, attachment);
    assert_eq!(reopened_launch, launch);
    let recovered = stack
        .register(RegisterFleetSession {
            workspace_id: Some(reopened_attachment.workspace_id),
            agent_program: serde_json::from_value(
                serde_json::to_value(reopened_launch.agent_program).unwrap(),
            )
            .unwrap(),
            session_kind: serde_json::from_value(
                serde_json::to_value(reopened_launch.session_kind).unwrap(),
            )
            .unwrap(),
            mode: RegisterMode::CrashRecovery {},
            ..request.clone()
        })
        .await;
    let RegisterFleetSessionReply::Registered {
        central_session_id: recovered_id,
        address: recovered_address,
        secret: recovered_secret,
    } = recovered
    else {
        panic!("the matching Unconfirmed registration must recover");
    };
    assert_eq!(recovered_id, central_session_id);
    assert_eq!(recovered_address, registered_address);
    assert!(
        recovered_secret != original_secret,
        "recovery must rotate the secret"
    );
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x42; 32]));
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        request.agent_session_id.as_str(),
        recovered_id.as_str(),
    )
    .unwrap();
    let secret = SessionSecret::copy_from(recovered_secret.expose_secret()).unwrap();
    let _sealed = sealer.seal(&context, &secret).unwrap();
    let provider_binding = ProviderSessionBinding::new(recovered_id);
    store
        .save_provider_registration(
            &record.target,
            &attachment,
            &provider_binding,
            stack.clock.utc_now().timestamp_millis(),
        )
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    assert!(
        store
            .session_record(&record.target)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .provider_registration_state(&record.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered {
            attachment: attachment.clone(),
            binding: provider_binding
        })
    );

    let link = stack.registered_link();
    let call_port = stack.mac.system.central_calls();
    let end = EndFleetSession {
        target: EndSessionTarget::Address {
            agent_session_id: request.agent_session_id.clone(),
        },
        cause: RouterEndCause::GivenUp {},
    };
    let CentralWorkOutcome::Answered(EndFleetSessionReply::Settled {
        central_session_id: ended_id,
        address: ended_address,
        settlement,
    }) = call_port
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            end.clone(),
            stack.deadline(),
        )
        .await
    else {
        panic!("End must settle the registered address")
    };
    assert_eq!(ended_id, central_session_id);
    assert_eq!(ended_address, registered_address);
    let replay = call_port
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            end,
            stack.deadline(),
        )
        .await;
    assert!(
        matches!(replay, CentralWorkOutcome::Answered(EndFleetSessionReply::AlreadySettled { central_session_id: id, address, settlement: original }) if id == central_session_id && address == registered_address && original == settlement)
    );
    let permit = call_port.subscribe_registered_link().next_reconnect().await.unwrap();
    assert_eq!(permit.link(),&link);
    let CentralWorkOutcome::Answered(page) = call_port
        .catch_up::<EndedSessionsSinceRpc>(
            &permit,
            link.enrollment().organization_id.clone(),
            EndedSessionsSince {
                since: "2000-01-01T00:00:00.000Z".to_owned().try_into().unwrap(),
                after: None,
                limit: Default::default(),
            },
            Duration::from_secs(5),
        )
        .await
    else {
        panic!("EndedSince must return a page from Central")
    };
    let [item] = page.sessions.as_slice() else {
        panic!("expected one Central settlement")
    };
    assert_eq!(item.central_session_id, central_session_id);
    assert_eq!(item.agent_session_id, request.agent_session_id);
    assert_eq!(item.settlement, settlement);
    let ending = ProviderSessionEnding::Settled {
        central_session_id: item.central_session_id.clone(),
        settlement: serde_json::from_value(serde_json::to_value(&item.settlement).unwrap())
            .unwrap(),
    };
    assert!(
        store
            .settle_provider_registration(
                &record.target,
                &attachment,
                &ending,
                stack.clock.utc_now().timestamp_millis()
            )
            .await
            .unwrap()
    );
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&stack.session_database)
        .await
        .unwrap();
    assert_eq!(
        store
            .provider_registration_state(&record.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Ended { attachment, ending })
    );
    store.close().await.unwrap();
    assert_eq!(
        stack.register(request).await,
        RegisterFleetSessionReply::AddressEnded {}
    );
    stack.close().await;
}
