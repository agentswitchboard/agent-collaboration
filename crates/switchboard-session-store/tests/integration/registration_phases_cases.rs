fn record(endpoint: &str, agent_session_id: &str) -> TestResult<ProviderSessionRecord> {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint": { "endpointId": endpoint, "serviceId": SERVICE_ID },
        "sessionId": agent_session_id,
    }))?;
    let authority: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    Ok(ProviderSessionRecord {
        antigravity_account_id: None,
        target,
        working_directory: "/fixture/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: authority.clone(),
        approver: authority,
        updated_at_ms: 10,
        resume: ProviderSessionResumeInputs::default(),
    })
}

fn attachment() -> TestResult<ProviderRegistrationAttachment> {
    Ok(ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse()?,
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22"
            .to_owned()
            .try_into()?,
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23"
            .to_owned()
            .try_into()?,
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse()?,
    })
}

fn launch(agent_program: StoredHarness) -> ProviderRegistrationLaunch {
    ProviderRegistrationLaunch {
        agent_program,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    }
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A mismatched durable state is a test failure."
)]
async fn registration_reopens_each_phase_and_settles_once() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let original = record("claude-local", "managed-conversation")?;
    let attachment = attachment()?;
    let launch = launch(StoredHarness::Claude);
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x53; 32]));
    let sealer = SessionSecretSealer::load(&custody).await?;
    let secret = SessionSecret::copy_from("del16-storage-plaintext-canary-7f5536c5")
        .ok_or("nonempty canary")?;
    let agent_session_id = String::from(original.target.session_id.clone());
    let secret_context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        &agent_session_id,
        CENTRAL_ID,
    )?;
    let binding = ProviderSessionBinding::new(CENTRAL_ID.parse()?);

    store
        .record_provider_launch(&original, &attachment, &launch)
        .await?;
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.provider_registration_state(&original.target).await?,
        Some(ProviderRegistrationState::Launched {
            attachment: attachment.clone(),
            launch
        })
    );
    assert_eq!(store.session_record(&original.target).await?, None);
    assert!(
        store
            .list_sessions(&original.target.endpoint)
            .await?
            .is_empty()
    );

    let mut wrong_enrollment = attachment.clone();
    wrong_enrollment.enrollment_id = "019abcde-f001-7a23-8b45-6789abcdef26"
        .to_owned()
        .try_into()?;
    assert!(matches!(
        store
            .save_provider_registration(&original.target, &wrong_enrollment, &binding, 12)
            .await,
        Err(ProviderOperationStoreError::TransitionConflict)
    ));
    store
        .save_provider_registration(&original.target, &attachment, &binding, 20)
        .await?;
    let wal_path = root.path().join("provider-operations.sqlite-wal");
    for file in [&path, &wal_path] {
        assert!(
            !fs::read(file)?
                .windows(secret.expose_secret().len())
                .any(|window| window == secret.expose_secret().as_bytes())
        );
    }
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    let Some(ProviderRegistrationState::Registered {
        attachment: reopened_attachment,
        binding: reopened_binding,
    }) = store.provider_registration_state(&original.target).await?
    else {
        return Err("registered row missing on reopen".into());
    };
    assert_eq!(reopened_attachment, attachment);
    assert_eq!(reopened_binding, binding);
    let _sealed_roundtrip =
        sealer.open(&secret_context, &sealer.seal(&secret_context, &secret)?)?;
    assert!(
        !fs::read(&path)?
            .windows(secret.expose_secret().len())
            .any(|window| window == secret.expose_secret().as_bytes())
    );
    let mut expected_record = original.clone();
    expected_record.updated_at_ms = 20;
    assert_eq!(
        store.session_record(&original.target).await?,
        Some(expected_record)
    );

    let ending = ProviderSessionEnding::Settled {
        central_session_id: binding.central_session_id.clone(),
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::Revoked {},
            time: StoredSessionTime::try_from("2026-12-03T11:20:00.000Z".to_owned())?,
        },
    };
    assert!(
        !store
            .settle_provider_registration(
                &original.target,
                &attachment,
                &ProviderSessionEnding::Unbound,
                21
            )
            .await?
    );
    assert!(
        store
            .settle_provider_registration(&original.target, &attachment, &ending, 25)
            .await?
    );
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(
        !store
            .settle_provider_registration(&original.target, &attachment, &ending, 30)
            .await?
    );
    assert!(matches!(
        store
            .save_provider_registration(&original.target, &attachment, &binding, 30)
            .await,
        Err(ProviderOperationStoreError::TransitionConflict)
    ));
    assert_eq!(
        store.provider_registration_state(&original.target).await?,
        Some(ProviderRegistrationState::Ended { attachment, ending })
    );
    assert_eq!(store.session_record(&original.target).await?, None);
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A mismatched Codex registration or read is a test failure."
)]
async fn codex_launch_round_trips_as_registered_without_an_account_pin() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let mut codex = record("codex-local", "codex-sidekick")?;
    let attachment = attachment()?;
    let launch = launch(StoredHarness::Codex);
    let id = "codex-sidekick".parse()?;

    let mut wrong_launch = launch.clone();
    wrong_launch.agent_program = StoredHarness::Claude;
    assert!(matches!(
        store
            .record_provider_launch(&codex, &attachment, &wrong_launch)
            .await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    codex.antigravity_account_id = Some("019abcde-f001-7a23-8b45-6789abcdef30".parse()?);
    assert!(matches!(
        store
            .record_provider_launch(&codex, &attachment, &launch)
            .await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    codex.antigravity_account_id = None;
    store
        .record_provider_launch(&codex, &attachment, &launch)
        .await?;
    assert_eq!(
        store.unsettled_provider_registrations().await?,
        vec![(
            codex.target.clone(),
            ProviderRegistrationState::Launched {
                attachment: attachment.clone(),
                launch,
            }
        )]
    );
    assert_eq!(store.session_record(&codex.target).await?, None);

    let binding = ProviderSessionBinding::new(CENTRAL_ID.parse()?);
    store
        .save_provider_registration(&codex.target, &attachment, &binding, 20)
        .await?;
    store.close().await?;

    let mut reopened = ProviderOperationStore::open(&path).await?;
    reopened.restrict_registered_reads(|_, _| true);
    assert_eq!(
        reopened.session_target(&id).await?,
        Some(codex.target.clone())
    );
    let Some(switchboard_session_store_contracts::ProviderRegistrationRead::Readable(registered)) =
        reopened.lookup_provider_registration(&id).await?
    else {
        return Err("the Codex binding was not readable".into());
    };
    assert_eq!(
        (registered.target, registered.attachment, registered.binding),
        (codex.target.clone(), attachment, binding)
    );
    codex.updated_at_ms = 20;
    assert_eq!(
        reopened.session_record(&codex.target).await?,
        Some(codex.clone())
    );
    assert_eq!(
        reopened.list_sessions(&codex.target.endpoint).await?,
        vec![codex]
    );
    Ok(())
}
