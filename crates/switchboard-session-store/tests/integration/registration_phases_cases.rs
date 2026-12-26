fn record(endpoint: &str, agent_session_id: &str) -> TestResult<ProviderSessionRecord> {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint": { "endpointId": endpoint, "serviceId": SERVICE_ID },
        "sessionId": agent_session_id,
    }))?;
    let authority: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    Ok(ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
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

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A different winning pin or a silently accepted corrupt row is a test failure."
)]
async fn central_and_provider_pins_share_one_winner_across_reopen() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut left = ProviderOperationStore::open(&path).await?;
    let record = record("claude-local", "provider-key")?;
    let attachment = attachment()?;
    let binding = ProviderSessionBinding::new(CENTRAL_ID.parse()?);
    let address = workspace_ids::SessionRef {
        machine_id: attachment.machine_id.clone(),
        session_id: binding.central_session_id.as_str().parse()?,
    };
    let central = uuid::Uuid::parse_str(address.session_id.as_str())?;
    let first = uuid::Builder::from_unix_timestamp_millis(1, &[1; 10]).into_uuid();
    let second = uuid::Builder::from_unix_timestamp_millis(2, &[2; 10]).into_uuid();
    let target = &record.target;
    assert!(matches!(
        left.pin_account_profile_if_absent(target, first).await,
        Err(ProviderOperationStoreError::NotFound)
    ));
    left.record_provider_launch(&record, &attachment, &launch(StoredHarness::Claude))
        .await?;
    left.save_provider_registration(target, &attachment, &binding, 20)
        .await?;
    assert_eq!(left.account_profile_pin(target).await?, None);
    assert_eq!(
        left.account_profile_pin_by_central_session(central).await?,
        None
    );
    let mut right = ProviderOperationStore::open(&path).await?;
    let (provider_result, central_result) = tokio::join!(
        left.pin_account_profile_if_absent(target, first),
        right.pin_account_profile_by_central_session_if_absent(central, second)
    );
    let winner = provider_result?;
    assert!([first, second].contains(&winner));
    assert_eq!(central_result?, winner);
    assert_eq!(
        right.pin_account_profile_if_absent(target, second).await?,
        winner
    );
    assert_eq!(
        left.pin_account_profile_by_central_session_if_absent(central, first)
            .await?,
        winner
    );
    left.close().await?;
    right.close().await?;
    let mut reopened = ProviderOperationStore::open(&path).await?;
    assert_eq!(reopened.account_profile_pin(target).await?, Some(winner));
    assert_eq!(
        reopened
            .account_profile_pin_by_central_session(central)
            .await?,
        Some(winner)
    );
    for bad in [uuid::Uuid::nil(), uuid::Uuid::from_u128(7 << 76)] {
        assert!(matches!(
            reopened.pin_account_profile_if_absent(target, bad).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        assert!(matches!(
            reopened
                .pin_account_profile_by_central_session_if_absent(central, bad)
                .await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
        assert!(
            reopened
                .account_profile_pin_by_central_session(bad)
                .await
                .is_err()
        );
    }
    let mut raw =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    sqlx::query("UPDATE provider_session_records SET account_profile_id='00000000-0000-0000-0000-000000000000'").execute(&mut raw).await?;
    assert!(matches!(
        reopened.account_profile_pin(target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        reopened
            .pin_account_profile_by_central_session_if_absent(central, second)
            .await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check the stored account while fixture errors propagate."
)]
async fn saved_session_path_on_a_filled_254_store_is_never_guessed() -> TestResult {
    use switchboard_session_store_contracts::SavedSessionPath;
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut db = SqliteConnection::connect_with(&options).await?;
    let shipped = sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version <= 202612230001)
            .cloned()
            .collect(),
    );
    shipped.run_direct(None, &mut db, false).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations WHERE success=1")
            .fetch_one(&mut db)
            .await?,
        10
    );
    let old = record("claude-local", "from-254")?;
    sqlx::query(
        "INSERT INTO provider_session_records (
        target_service_id,target_endpoint_id,target_session_id,working_directory,
        requested_policy_json,created_by_json,approver_json,updated_at_ms,
        requested_mode,work_roots_json,scratch_folder,antigravity_account_id
    ) VALUES(?,?,?,?,?,?,?,?,NULL,NULL,NULL,NULL)",
    )
    .bind(SERVICE_ID)
    .bind("claude-local")
    .bind("from-254")
    .bind("/fixture/project")
    .bind(serde_json::to_string(&old.requested_policy)?)
    .bind(serde_json::to_string(&old.created_by)?)
    .bind(serde_json::to_string(&old.approver)?)
    .bind(old.updated_at_ms)
    .execute(&mut db)
    .await?;
    db.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.session_record(&old.target).await?.as_ref(),
        Some(&old)
    );
    assert_eq!(
        store.saved_session_path(&old.target).await?,
        Some(SavedSessionPath::BeforeAccounts)
    );
    let mut update = old.clone();
    update.account_profile_id = Some("019abcde-f001-7a23-8b45-6789abcdef31".to_owned().try_into()?);
    store.record_session(&update).await?;
    assert_eq!(
        store.saved_session_path(&old.target).await?,
        Some(SavedSessionPath::BeforeAccounts)
    );
    let damaged = record("claude-local", "bad-pin")?;
    store.record_session(&damaged).await?;
    let mut db = SqliteConnection::connect_with(&options).await?;
    sqlx::query("UPDATE provider_session_records SET account_profile_id='invalid' WHERE target_session_id='bad-pin'").execute(&mut db).await?;
    assert!(store.saved_session_path(&damaged.target).await.is_err());
    assert!(store.session_record(&damaged.target).await.is_err());
    assert_eq!(
        store.list_sessions(&old.target.endpoint).await?.as_slice(),
        std::slice::from_ref(&old)
    );
    sqlx::query(
        "ALTER TABLE provider_session_records RENAME COLUMN account_profile_id TO unreadable",
    )
    .execute(&mut db)
    .await?;
    assert!(store.saved_session_path(&old.target).await.is_err());
    store.close().await?;
    Ok(())
}
