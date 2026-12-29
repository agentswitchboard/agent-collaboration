#[tokio::test]
async fn previous_generation_uncertainty_does_not_block_target() -> TestResult {
    uncertainty_generation_scope(false).await
}

#[tokio::test]
async fn previous_generation_targetless_uncertainty_does_not_block() -> TestResult {
    uncertainty_generation_scope(true).await
}

async fn uncertainty_generation_scope(targetless: bool) -> TestResult {
    let database = TestDatabase::new("generation-uncertainty")?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    let record = admitted_record(
        store
            .admit(admission("01900000-0000-7000-8000-000000000001", 1)?)
            .await?,
    )?;
    store
        .mark_may_have_dispatched(&record.operation_id, 2)
        .await?;
    if !targetless {
        store
            .record_target(&record.operation_id, &target()?, 3)
            .await?;
    }
    store
        .record_terminal(
            &record.operation_id,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::Unresolved,
            None,
            4,
        )
        .await?;
    let before = store
        .inspect(&record.operation_id)
        .await?
        .ok_or("missing unknown operation")?;
    store.close().await?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    ensure_eq!(
        store
            .blocking_uncertain_operation_ids(&binding()?, Some(&target()?))
            .await?,
        vec![record.operation_id.clone()]
    );
    ensure_eq!(
        store
            .blocking_uncertain_operation_ids(&binding()?, None)
            .await?,
        if targetless {
            vec![record.operation_id.clone()]
        } else {
            vec![]
        }
    );
    for epoch_changed in [false, true] {
        let mut restarted = binding()?;
        if epoch_changed {
            restarted.generation.service_epoch =
                UuidIdentity::try_from("00000000-0000-4000-8000-000000000099".to_owned())?;
        } else {
            restarted.generation.generation = GenerationNumber::try_from(99)?;
        }
        ensure!(
            store
                .blocking_uncertain_operation_ids(&restarted, Some(&target()?))
                .await?
                .is_empty()
        );
        ensure!(
            store
                .blocking_uncertain_operation_ids(&restarted, None)
                .await?
                .is_empty()
        );
    }
    ensure_eq!(store.inspect(&record.operation_id).await?, Some(before));
    store.close().await?;
    Ok(())
}

#[tokio::test]
async fn migration_reopens_populated_database_and_schema_is_metadata_only() -> TestResult {
    let database = TestDatabase::new("schema")?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    let admitted = store
        .admit(admission("018f1f62-6571-7ef0-8f0c-001122334455", 1_000)?)
        .await?;
    let record = admitted_record(admitted)?;
    store.close().await?;

    let mut store = ProviderOperationStore::open(&database.path).await?;
    ensure!(store.inspect(&record.operation_id).await?.is_some());
    store.close().await?;

    let mut connection =
        SqliteConnection::connect(&format!("sqlite:{}", database.path.display())).await?;
    let columns = sqlx::query("PRAGMA table_info(provider_operations)")
        .fetch_all(&mut connection)
        .await?
        .into_iter()
        .map(|row| row.try_get::<String, _>("name"))
        .collect::<Result<Vec<_>, _>>()?;
    ensure_eq!(
        columns,
        [
            "operation_id",
            "operation_kind",
            "binding_json",
            "target_service_id",
            "target_endpoint_id",
            "target_session_id",
            "stage",
            "effect",
            "reconciliation_state",
            "admitted_at_ms",
            "dispatched_at_ms",
            "terminal_at_ms",
            "updated_at_ms",
            "terminal_stop_reason",
            "antigravity_account_id",
            "caller_central_session_id",
            "turn_id",
            "history_id",
        ]
    );
    let forbidden = [
        "prompt",
        "payload",
        "payload_hash",
        "reply",
        "result",
        "tool_output",
        "error",
        "canonical_request",
        "transcript",
    ];
    ensure!(
        columns
            .iter()
            .all(|column| !forbidden.contains(&column.as_str()))
    );
    sqlx::query("ALTER TABLE provider_operations ADD COLUMN payload TEXT")
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    ensure!(matches!(
        ProviderOperationStore::open(&database.path).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}

#[tokio::test]
async fn terminal_stop_reason_migration_preserves_existing_operation_records() -> TestResult {
    let database = TestDatabase::new("stop-reason-migration")?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    let operation_id = operation_id("018f1f62-6571-7ef0-8f0c-001122334478")?;
    admitted_record(
        store
            .admit(admission(operation_id.as_str(), 1_000)?)
            .await?,
    )?;
    store.mark_may_have_dispatched(&operation_id, 1_100).await?;
    store
        .record_target(&operation_id, &target()?, 1_200)
        .await?;
    store
        .record_terminal(
            &operation_id,
            ProviderOperationEffect::Applied,
            ProviderReconciliationState::Confirmed,
            None,
            1_300,
        )
        .await?;
    store.close().await?;

    let mut connection =
        SqliteConnection::connect(&format!("sqlite:{}", database.path.display())).await?;
    // Undo later additions first so the populated fixture replays migrations in order.
    sqlx::query("DROP TABLE ephemeral_side_forks")
        .execute(&mut connection)
        .await?;
    for statement in [
        "DROP INDEX provider_session_records_pending_restart",
        "ALTER TABLE provider_session_records DROP COLUMN pending_restart_recorded_at_ms",
        "ALTER TABLE provider_session_records DROP COLUMN pending_restart_input_id",
        "ALTER TABLE provider_session_records DROP COLUMN pending_restart_turn_id",
        "ALTER TABLE provider_session_records DROP COLUMN last_warm_input_id",
        "ALTER TABLE provider_session_records DROP COLUMN last_real_turn_ended_at_ms",
    ] {
        sqlx::query(statement).execute(&mut connection).await?;
    }
    sqlx::query("ALTER TABLE provider_operations DROP COLUMN history_id")
        .execute(&mut connection)
        .await?;
    sqlx::query("ALTER TABLE provider_operations DROP COLUMN turn_id")
        .execute(&mut connection)
        .await?;
    sqlx::query("ALTER TABLE provider_operations DROP COLUMN caller_central_session_id")
        .execute(&mut connection)
        .await?;
    sqlx::query("ALTER TABLE provider_session_records DROP COLUMN antigravity_account_id")
        .execute(&mut connection)
        .await?;
    sqlx::query("ALTER TABLE provider_operations DROP COLUMN antigravity_account_id")
        .execute(&mut connection)
        .await?;
    sqlx::query("ALTER TABLE provider_operations DROP COLUMN terminal_stop_reason")
        .execute(&mut connection)
        .await?;
    sqlx::query(
        "DELETE FROM _sqlx_migrations WHERE version IN (202609250001,202612110001,20261228000001,20261228000002)",
    )
    .execute(&mut connection)
    .await?;
    connection.close().await?;

    let mut store = ProviderOperationStore::open(&database.path).await?;
    let migrated = store
        .inspect(&operation_id)
        .await?
        .ok_or("migration lost terminal operation")?;
    ensure_eq!(migrated.target, Some(target()?));
    ensure_eq!(migrated.stage, ProviderOperationStage::Terminal);
    ensure_eq!(migrated.effect, ProviderOperationEffect::Applied);
    ensure_eq!(migrated.terminal_stop_reason, None);
    ensure_eq!(migrated.admitted_at_ms, 1_000);
    ensure_eq!(migrated.dispatched_at_ms, Some(1_100));
    ensure_eq!(migrated.terminal_at_ms, Some(1_300));
    Ok(())
}

#[tokio::test]
async fn legacy_binding_migration_preserves_existing_operation_and_rejects_invalid_binding()
-> TestResult {
    let database = TestDatabase::new("binding-migration")?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    let operation_id = operation_id("018f1f62-6571-7ef0-8f0c-001122334477")?;
    admitted_record(
        store
            .admit(admission(operation_id.as_str(), 1_000)?)
            .await?,
    )?;
    store.close().await?;

    let mut connection =
        SqliteConnection::connect(&format!("sqlite:{}", database.path.display())).await?;
    let legacy_json = serde_json::to_string(&binding()?)?;
    sqlx::query("UPDATE provider_operations SET binding_json=? WHERE operation_id=?")
        .bind(&legacy_json)
        .bind(operation_id.as_str())
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    ensure_eq!(
        store
            .inspect(&operation_id)
            .await?
            .ok_or("legacy decode lost")?
            .binding,
        ConversationBindingIdentity::ExternalProvider {
            binding: binding()?
        }
    );
    store.close().await?;
    let mut connection =
        SqliteConnection::connect(&format!("sqlite:{}", database.path.display())).await?;
    sqlx::raw_sql(include_str!(
            "../../../switchboard-session-store/migrations/202609240001_conversation_binding_identity.sql"
    ))
    .execute(&mut connection)
    .await?;
    connection.close().await?;

    let mut store = ProviderOperationStore::open(&database.path).await?;
    let preserved = store
        .inspect(&operation_id)
        .await?
        .ok_or("legacy row lost")?;
    ensure_eq!(
        preserved.binding,
        ConversationBindingIdentity::ExternalProvider {
            binding: binding()?
        }
    );
    ensure_eq!(preserved.stage, ProviderOperationStage::Admitted);
    store.close().await?;

    let mut connection =
        SqliteConnection::connect(&format!("sqlite:{}", database.path.display())).await?;
    sqlx::query("UPDATE provider_operations SET binding_json=? WHERE operation_id=?")
        .bind(r#"{"kind":"codexAcp","endpoint":{"bad":true}}"#)
        .bind(operation_id.as_str())
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    let mut store = ProviderOperationStore::open(&database.path).await?;
    ensure!(matches!(
        store.inspect(&operation_id).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}
