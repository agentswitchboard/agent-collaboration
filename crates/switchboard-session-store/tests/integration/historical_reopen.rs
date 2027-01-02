use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderPromptStopReason,
    ProviderReconciliationState, ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{fs, os::unix::fs::MetadataExt as _, path::Path};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderOperationRecord, ProviderRegistrationState, ProviderSessionRecord,
    ProviderSessionResumeInputs,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const HISTORICAL_DATABASE: &[u8] =
    include_bytes!("../fixtures/c172f363b-provider-operations.sqlite");
const SERVICE_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const MIGRATION_VERSIONS: [i64; 5] = [
    202609200001,
    202609240001,
    202609240002,
    202609250001,
    202611170001,
];

#[derive(Debug, Eq, PartialEq, sqlx::FromRow)]
struct AppliedMigration {
    version: i64,
    description: String,
    installed_on: String,
    success: bool,
    checksum: Vec<u8>,
    execution_time: i64,
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup errors propagate while assertions identify the violated contract."
)]
async fn filled_0288_store_atomic_switch_commit_survives_reopen_and_detects_conflicts() -> TestResult
{
    use switchboard_session_account_switch::machine::{Route, SwitchRequest, SwitchState};
    use switchboard_session_payloads::session_account::{
        AccountSwitchRefusalCode as Code, AccountSwitchTiming as Timing,
        SessionAccountSwitchOutcome as Outcome,
    };
    use switchboard_session_store::account_switch::SwitchAddress;
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    fs::write(&path, HISTORICAL_DATABASE)?;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    sqlx::migrate!("./migrations")
        .run_direct(Some(20261230000002), &mut db, false)
        .await?;
    db.close().await?;
    let address = SwitchAddress {
        service: SERVICE_ID,
        endpoint: "claude-local",
        session: "saved-with-setup",
        session_key: "fixture",
    };
    let mut store = ProviderOperationStore::open(&path).await?;
    for record in expected_sessions()? {
        assert_eq!(
            store.session_record(&record.target).await?.as_ref(),
            Some(&record)
        );
    }
    let request = SwitchRequest {
        request_id: "01890f2e-7b4c-7cc0-98c4-000000000001".parse()?,
        switch_id: "01890f2e-7b4c-7cc0-98c4-000000000002".parse()?,
        route: Route::Proxy {
            from: Some("a".into()),
        },
        to: "b".into(),
        to_label: "B".into(),
        warnings: vec![],
        timing: Timing::AtTurnEnd,
    };
    let pending = SwitchState::RebindingAffinity(request.clone());
    assert_eq!(
        store.account_switch_state(&address).await?,
        SwitchState::Idle
    );
    store
        .persist_account_switch(&address, &SwitchState::Idle, &pending, 12)
        .await?;
    assert!(
        store
            .persist_account_switch(&address, &SwitchState::Idle, &pending, 13)
            .await
            .is_err()
    );
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(store.account_switch_state(&address).await?, pending);
    let outcome = Outcome::Switched {
        switch_id: request.switch_id.to_string(),
        from_profile_id: Some("a".into()),
        to_profile_id: "b".into(),
        to_label: "B".into(),
        warnings: vec![],
    };
    let receipt = "01890f2e-7b4c-7cc0-98c4-000000000003".parse()?;
    store
        .atomic_commit_receipt_and_clear_switch(&address, &request, &receipt, &outcome, 14)
        .await?;
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.account_switch_state(&address).await?,
        SwitchState::Idle
    );
    assert_eq!(
        store
            .account_switch_receipt("fixture", &request.request_id, Some("b"), request.timing)
            .await?,
        Some(outcome)
    );
    assert_eq!(
        store
            .account_switch_receipt("fixture", &request.request_id, Some("c"), request.timing)
            .await?,
        Some(Outcome::Refused {
            code: Code::RequestIdConflict
        })
    );
    // A duplicate receipt insertion must roll back the state clear in the same transaction.
    let mut other = request.clone();
    other.request_id = "01890f2e-7b4c-7cc0-98c4-000000000004".parse()?;
    other.switch_id = "01890f2e-7b4c-7cc0-98c4-000000000005".parse()?;
    let next = SwitchState::RebindingAffinity(other.clone());
    store
        .persist_account_switch(&address, &SwitchState::Idle, &next, 15)
        .await?;
    assert!(
        store
            .atomic_commit_receipt_and_clear_switch(
                &address,
                &other,
                &receipt,
                &Outcome::Refused {
                    code: Code::AffinityRebindFailed
                },
                16
            )
            .await
            .is_err()
    );
    assert_eq!(store.account_switch_state(&address).await?, next);
    Ok(())
}

async fn applied_migrations(path: &Path) -> TestResult<Vec<AppliedMigration>> {
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .immutable(true),
    )
    .await?;
    let history = sqlx::query_as(
        "SELECT version, description, installed_on, success, checksum, execution_time
         FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(&mut connection)
    .await?;
    connection.close().await?;
    Ok(history)
}

fn session_ref(endpoint_id: &str, session_id: &str) -> TestResult<SessionRef> {
    Ok(serde_json::from_value(json!({
        "endpoint": { "endpointId": endpoint_id, "serviceId": SERVICE_ID },
        "sessionId": session_id,
    }))?)
}

fn expected_sessions() -> TestResult<[ProviderSessionRecord; 2]> {
    let policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    Ok([
        ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: session_ref("claude-local", "saved-with-setup")?,
            working_directory: "/v5-historical/project-a".to_owned().try_into()?,
            requested_policy: policy.clone(),
            created_by: session_ref("codex-local", "historical-creator")?.into(),
            approver: serde_json::from_value::<ProviderIdentity>(
                json!({ "humanId": "historical-approver" }),
            )?,
            updated_at_ms: 1_795_000_000_010,
            resume: ProviderSessionResumeInputs {
                requested_model: None,
                requested_effort: None,
                provider_resume_session_id: None,
                requested_mode: Some("auto".into()),
                work_roots: Some(vec![
                    "/v5-historical/project-a".to_owned().try_into()?,
                    "/v5-historical/shared".to_owned().try_into()?,
                ]),
                scratch_folder: Some("/v5-historical/scratch/session-a".to_owned().try_into()?),
            },
        },
        ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: session_ref("claude-local", "saved-without-setup")?,
            working_directory: "/v5-historical/project-b".to_owned().try_into()?,
            requested_policy: policy,
            created_by: serde_json::from_value::<ProviderIdentity>(
                json!({ "humanId": "historical-creator" }),
            )?,
            approver: session_ref("codex-local", "historical-approver")?.into(),
            updated_at_ms: 1_795_000_000_044,
            resume: ProviderSessionResumeInputs {
                requested_model: None,
                requested_effort: None,
                provider_resume_session_id: None,
                requested_mode: None,
                work_roots: None,
                scratch_folder: None,
            },
        },
    ])
}

fn expected_operation() -> TestResult<ProviderOperationRecord> {
    let target = session_ref("claude-local", "saved-with-setup")?;
    let binding: ConversationBindingIdentity = serde_json::from_value(json!({
        "kind": "externalProvider",
        "binding": {
            "endpoint": {
                "endpointId": "claude-local",
                "serviceId": SERVICE_ID,
            },
            "bindingId": "historical-claude-binding",
            "runtime": {
                "provider": "claudeCode",
                "runtimeName": "historical-provider",
                "runtimeVersion": "2.4.1",
            },
            "transport": "stdioAcp",
            "generation": {
                "serviceEpoch": "019abcde-f001-7a23-8b45-6789abcdef21",
                "generation": 7,
            },
            "capabilities": [{
                "name": "prompt",
                "status": "supported",
                "evidence": "advertised",
            }],
        },
    }))?;
    Ok(ProviderOperationRecord {
        caller_central_session_id: None,
        turn_id: None,
        history_id: None,
        antigravity_account_id: None,
        operation_id: OperationId::try_from("019abcde-f001-7a23-8b45-6789abcdef22".to_owned())?,
        operation_kind: ProviderOperationKind::ConversationPrompt,
        binding,
        target: Some(target),
        stage: ProviderOperationStage::Terminal,
        effect: ProviderOperationEffect::Applied,
        reconciliation_state: ProviderReconciliationState::Confirmed,
        admitted_at_ms: 1_795_000_000_011,
        dispatched_at_ms: Some(1_795_000_000_022),
        terminal_at_ms: Some(1_795_000_000_033),
        terminal_stop_reason: Some(ProviderPromptStopReason::MaxTokens),
        updated_at_ms: 1_795_000_000_033,
    })
}

#[tokio::test]
async fn startup_settles_prior_prompts_but_preserves_active_and_recoverable_operations() {
    use collaboration_protocol::{ProviderKind, UuidIdentity};
    use switchboard_session_store_contracts::ProviderOperationAdmission;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let previous = expected_operation().unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let current =
        UuidIdentity::try_from("019abcde-f001-7a23-8b45-6789abcdef33".to_owned()).unwrap();
    let [queued, marked, recovery, active] = [(); 4].map(|()| OperationId::generate());
    for id in [&queued, &marked, &recovery, &active] {
        let mut binding = previous.binding.external_provider().unwrap().clone();
        let mut target = previous.target.clone().unwrap();
        if id == &active {
            binding.generation.service_epoch = current.clone();
        }
        let (operation_kind, pin) = if id == &recovery {
            binding.runtime.provider = ProviderKind::Antigravity;
            target = session_ref("antigravity-local", "recover-me").unwrap();
            binding.endpoint = target.endpoint.clone();
            (
                ProviderOperationKind::ConversationCreate,
                Some(uuid::Uuid::parse_str("019abcde-f001-7a23-8b45-6789abcdef34").unwrap()),
            )
        } else {
            (ProviderOperationKind::ConversationPrompt, None)
        };
        let admission = ProviderOperationAdmission {
            operation_id: id.clone(),
            operation_kind,
            binding: ConversationBindingIdentity::ExternalProvider { binding },
            admitted_at_ms: 1,
        };
        store
            .admit_with_target(
                admission,
                Some(&target),
                (id != &queued).then_some(2),
                pin,
                || true,
            )
            .await
            .unwrap()
            .unwrap();
    }
    store.close().await.unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let unresolved = "SELECT count(*) FROM provider_operations WHERE stage = 'mayHaveDispatched' AND reconciliation_state = 'unresolved'";
    assert_eq!(
        sqlx::query_scalar::<_, i64>(unresolved)
            .fetch_one(&mut db)
            .await
            .unwrap(),
        3
    );
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let recovery_before = store.inspect(&recovery).await.unwrap().unwrap();
    let active_before = store.inspect(&active).await.unwrap().unwrap();
    assert_eq!(
        store
            .settle_prior_epoch_operations(&current, 3)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .settle_prior_epoch_operations(&current, 4)
            .await
            .unwrap(),
        0
    );
    store.close().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(unresolved)
            .fetch_one(&mut db)
            .await
            .unwrap(),
        2
    );
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    for (id, effect, reconciliation) in [
        (
            queued,
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
        ),
        (
            marked,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::NotReconcilable,
        ),
    ] {
        let row = store.inspect(&id).await.unwrap().unwrap();
        assert_eq!(row.stage, ProviderOperationStage::Terminal);
        assert_eq!(
            (row.effect, row.reconciliation_state),
            (effect, reconciliation)
        );
        assert_eq!(row.terminal_at_ms, Some(3));
    }
    for row in [recovery_before, active_before] {
        assert_eq!(row.stage, ProviderOperationStage::MayHaveDispatched);
        assert_eq!(row.effect, ProviderOperationEffect::Unknown);
        assert_eq!(
            row.reconciliation_state,
            ProviderReconciliationState::Unresolved
        );
        assert_eq!(
            store.inspect(&row.operation_id).await.unwrap().as_ref(),
            Some(&row)
        );
    }
    assert_eq!(
        store.inspect(&previous.operation_id).await.unwrap(),
        Some(previous)
    );
    store.close().await.unwrap();
}

#[tokio::test]
async fn startup_leaves_codex_and_saved_session_admissions_untouched() {
    use switchboard_session_store_contracts::ProviderOperationAdmission;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let target = session_ref("codex-local", "saved").unwrap();
    let generation = expected_operation()
        .unwrap()
        .binding
        .external_provider()
        .unwrap()
        .generation
        .clone();
    let mut original = Vec::new();
    for binding in [
        ConversationBindingIdentity::CodexAcp {
            endpoint: target.endpoint.clone(),
            listener_path: "/tmp/test.sock".to_owned().try_into().unwrap(),
            generation,
        },
        ConversationBindingIdentity::SavedSession {
            endpoint: target.endpoint.clone(),
        },
    ] {
        let id = OperationId::generate();
        store
            .admit_with_target(
                ProviderOperationAdmission {
                    operation_id: id.clone(),
                    operation_kind: ProviderOperationKind::ConversationClose,
                    binding,
                    admitted_at_ms: 1,
                },
                Some(&target),
                None,
                None,
                || true,
            )
            .await
            .unwrap()
            .unwrap();
        original.push(store.inspect(&id).await.unwrap().unwrap());
    }
    let current = "019abcde-f001-7a23-8b45-6789abcdef33"
        .to_owned()
        .try_into()
        .unwrap();
    assert_eq!(
        store
            .settle_prior_epoch_operations(&current, 3)
            .await
            .unwrap(),
        0
    );
    for record in original {
        assert_eq!(
            store.inspect(&record.operation_id).await.unwrap().as_ref(),
            Some(&record)
        );
    }
    store.close().await.unwrap();
}

#[tokio::test]
async fn reopened_claude_queue_confirms_only_the_prompt_without_a_dispatch_mark() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("operations.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let previous = expected_operation().unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let running = OperationId::generate();
    let queued = OperationId::generate();
    for (id, mark) in [(&running, Some(2)), (&queued, None)] {
        let admission = switchboard_session_store_contracts::ProviderOperationAdmission {
            operation_id: id.clone(),
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: previous.binding.clone(),
            admitted_at_ms: 1,
        };
        store
            .admit_with_target(admission, previous.target.as_ref(), mark, None, || true)
            .await
            .unwrap()
            .expect("admission committed");
    }
    store.close().await.unwrap();

    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    for (id, stage, effect, reconciliation) in [
        (
            &running,
            ProviderOperationStage::MayHaveDispatched,
            ProviderOperationEffect::Unknown,
            ProviderReconciliationState::NotReconcilable,
        ),
        (
            &queued,
            ProviderOperationStage::Admitted,
            ProviderOperationEffect::None,
            ProviderReconciliationState::Confirmed,
        ),
    ] {
        let before = store.inspect(id).await.unwrap().unwrap();
        assert_eq!(before.stage, stage);
        let after = store
            .reconcile_unowned_operation(before.clone(), 3)
            .await
            .unwrap();
        assert_eq!(after.stage, ProviderOperationStage::Terminal);
        assert_eq!(after.effect, effect);
        assert_eq!(after.reconciliation_state, reconciliation);
        assert_eq!(after.dispatched_at_ms, before.dispatched_at_ms);
        assert_eq!(after.target, previous.target);
        assert_eq!(
            store
                .reconcile_unowned_operation(after.clone(), 4)
                .await
                .unwrap(),
            after
        );
        assert_eq!(store.inspect(id).await.unwrap(), Some(after));
    }
    assert_eq!(
        store.inspect(&previous.operation_id).await.unwrap(),
        Some(previous)
    );
    store.close().await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Comparison failures show the changed historic row or migration field."
)]
async fn keeps_all_applied_migrations_and_typed_records() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    fs::write(&path, HISTORICAL_DATABASE)?;
    let existing_file = fs::metadata(&path)?;
    let before = applied_migrations(&path).await?;
    let expected_operation = expected_operation()?;
    let [with_setup, without_setup] = expected_sessions()?;
    assert_eq!(
        before
            .iter()
            .map(|migration| migration.version)
            .collect::<Vec<_>>(),
        MIGRATION_VERSIONS
    );
    assert!(before.iter().all(|migration| migration.success));

    let mut store = ProviderOperationStore::open(&path).await?;
    let opened_operation = store.inspect(&expected_operation.operation_id).await?;
    let opened_with_setup = store.session_record(&with_setup.target).await?;
    let opened_without_setup = store.session_record(&without_setup.target).await?;
    let registration = store
        .provider_registration_state(&with_setup.target)
        .await?;
    let inventory = store.list_sessions(&with_setup.target.endpoint).await?;
    store.close().await?;
    let reopened_file = fs::metadata(&path)?;
    let after = applied_migrations(&path).await?;

    assert_eq!(
        (reopened_file.dev(), reopened_file.ino()),
        (existing_file.dev(), existing_file.ino()),
        "the store must open the existing file",
    );
    assert_eq!(after.len(), before.len() + 13);
    let (original_history, added) = after.split_at(before.len());
    assert_eq!(
        added
            .iter()
            .map(|migration| (migration.version, migration.success))
            .collect::<Vec<_>>(),
        vec![
            (202612030001, true),
            (202612040001, true),
            (202612110001, true),
            (202612220001, true),
            (202612230001, true),
            (202612250001, true),
            (202612260001, true),
            (20261228000001, true),
            (20261228000002, true),
            (20261229000001, true),
            (20261230000001, true),
            (20261230000002, true),
            (20270101000001, true),
        ]
    );
    assert_eq!(
        original_history, before,
        "all six original migration history columns"
    );
    assert_eq!(registration, Some(ProviderRegistrationState::Legacy));
    assert_eq!(opened_operation.as_ref(), Some(&expected_operation));
    assert_eq!(opened_with_setup.as_ref(), Some(&with_setup));
    assert_eq!(opened_without_setup.as_ref(), Some(&without_setup));
    assert_eq!(inventory, vec![without_setup, with_setup]);
    Ok(())
}

#[tokio::test]
async fn remote_reply_upgrade_preserves_filled_december_store() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("filled.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let migrations = sqlx::migrate!("./migrations");
    sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .filter(|m| m.version <= 202612260001)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM provider_operations),
                (SELECT count(*) FROM provider_session_records),
                MAX(version) FROM _sqlx_migrations",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(counts, (1, 2, 202612260001));
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let endpoint = session_ref("claude-local", "saved-with-setup")
        .unwrap()
        .endpoint;
    assert!(
        store
            .pending_ephemeral_forks(&endpoint)
            .await
            .unwrap()
            .is_empty()
    );
    store
        .record_ephemeral_fork(
            &endpoint,
            "temporary",
            "019f0000-0000-7000-8000-000000000001",
            42,
        )
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(
        store.pending_ephemeral_forks(&endpoint).await.unwrap(),
        ["temporary"]
    );
    store
        .clear_ephemeral_fork(&endpoint, "temporary")
        .await
        .unwrap();
    assert!(
        store
            .pending_ephemeral_forks(&endpoint)
            .await
            .unwrap()
            .is_empty()
    );
    let old = expected_operation().unwrap();
    assert_eq!(
        store.inspect(&old.operation_id).await.unwrap().as_ref(),
        Some(&old)
    );
    for session in expected_sessions().unwrap() {
        assert_eq!(
            store.session_record(&session.target).await.unwrap(),
            Some(session)
        );
    }
    store.close().await.unwrap();
    assert_eq!(
        applied_migrations(&path)
            .await
            .unwrap()
            .iter()
            .rev()
            .take(3)
            .map(|row| (row.version, row.success))
            .collect::<Vec<_>>(),
        [
            (20270101000001, true),
            (20261230000002, true),
            (20261230000001, true)
        ]
    );
}

#[tokio::test]
async fn warm_history_upgrades_populated_sessions_without_inventing_activity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("warm.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let migrations = sqlx::migrate!("./migrations");
    sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .filter(|m| m.version <= 20261228000001)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM provider_session_records")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        2
    );
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let [one, two] = expected_sessions().unwrap();
    assert!(store.take_pending_restart_turns().await.unwrap().is_empty());
    for session in [&one, &two] {
        assert_eq!(
            store
                .session_record(&session.target)
                .await
                .unwrap()
                .as_ref(),
            Some(session)
        );
        assert_eq!(
            store.last_warm_input_id(&session.target).await.unwrap(),
            None
        );
        assert_eq!(
            session.last_real_turn_ended_at(&mut store).await.unwrap(),
            None
        );
    }
    one.record_last_real_turn_ended_at(&mut store, 1_798_000_000_000)
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(
        store.last_real_turn_ended_at(&one.target).await.unwrap(),
        Some(1_798_000_000_000)
    );
    assert_eq!(
        store.last_real_turn_ended_at(&two.target).await.unwrap(),
        None
    );
    store.close().await.unwrap();
}

#[tokio::test]
async fn filled_store_preserves_old_sessions_and_reopens_confirmed_model_and_effort() {
    use std::sync::Arc;
    use switchboard_session_store::SharedSessionStore;
    use switchboard_session_store_contracts::{SessionStore, SessionStoreReadPort};
    use tokio::sync::Mutex;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("selections.sqlite");
    fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let migrations = sqlx::migrate!("./migrations");
    sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .filter(|migration| migration.version <= 20261228000002)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    let before: (i64,i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM provider_session_records), MAX(version) FROM _sqlx_migrations"
    ).fetch_one(&mut db).await.unwrap();
    assert_eq!(before, (2, 20261228000002));
    db.close().await.unwrap();

    let [mut first, other] = expected_sessions().unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    for session in [&first, &other] {
        assert_eq!(
            store
                .session_record(&session.target)
                .await
                .unwrap()
                .as_ref(),
            Some(session)
        );
    }
    let concrete = Arc::new(Mutex::new(store));
    let shared = SharedSessionStore::new(concrete.clone());
    let target = &first.target;
    let mut writer = shared.lock().await;
    writer
        .record_session_selection(
            target,
            Some("sonnet"),
            Some("high"),
            first.updated_at_ms + 1,
        )
        .await
        .unwrap();
    writer
        .record_session_selection(target, Some("sonnet"), None, first.updated_at_ms + 2)
        .await
        .unwrap();
    let saved = writer.session_record(target).await.unwrap().unwrap();
    assert_eq!(saved.resume.requested_effort.as_deref(), Some("high"));
    writer
        .record_session_selection(target, Some("haiku"), None, first.updated_at_ms + 3)
        .await
        .unwrap();
    let changed = writer.session_record(target).await.unwrap().unwrap();
    assert_eq!(changed.resume.requested_model.as_deref(), Some("haiku"));
    assert_eq!(changed.resume.requested_effort, None);
    writer
        .record_session_selection(target, None, Some("low"), first.updated_at_ms + 4)
        .await
        .unwrap();
    drop(writer);
    first.updated_at_ms += 4;
    first.resume.requested_model = Some("haiku".into());
    first.resume.requested_effort = Some("low".into());
    assert_eq!(
        shared.session_record(target).await.unwrap().as_ref(),
        Some(&first)
    );
    drop(shared);
    Arc::into_inner(concrete)
        .unwrap()
        .into_inner()
        .close()
        .await
        .unwrap();

    assert_eq!(
        applied_migrations(&path)
            .await
            .unwrap()
            .iter()
            .rev()
            .take(3)
            .map(|row| (row.version, row.success))
            .collect::<Vec<_>>(),
        [
            (20270101000001, true),
            (20261230000002, true),
            (20261230000001, true)
        ]
    );
    let mut reopened = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(
        reopened.session_record(target).await.unwrap().as_ref(),
        Some(&first)
    );
    assert_eq!(
        reopened.list_sessions(&target.endpoint).await.unwrap(),
        vec![other, first]
    );
    reopened.close().await.unwrap();
}
