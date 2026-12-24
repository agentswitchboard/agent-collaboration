use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, ProviderSessionResumeInputs,
};
use switchboard_session_store_contracts::{
    StoredEndCause, StoredHarness, StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};

type TestResult<Value = ()> = Result<Value, Box<dyn std::error::Error>>;

const SERVICE_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const CENTRAL_ID: &str = "019abcde-f001-7a23-8b45-6789abcdef25";

/// Oracle for durable state. The oracle only tracks whether the local row
/// was won, and which transition committed. It never reads the store's tags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpectedRow {
    Missing,
    Provisional,
    Visible,
    Final,
}

#[derive(Clone, Copy, Debug)]
enum StoreAction {
    Launch,
    Save,
    Settle,
    Reopen,
    StaleSave,
}

const CAMPAIGN_CASES: u64 = 50;
// Keep the small campaign's reachability reproducible across runner profiles.
const CAMPAIGN_SEED: u64 = 0xd316;

#[derive(Default)]
struct StoreReachability {
    histories: AtomicUsize,
    collision: AtomicUsize,
    stale_save: AtomicUsize,
    save_after_end: AtomicUsize,
    settle_launched: AtomicUsize,
    settle_registered: AtomicUsize,
    settle_again: AtomicUsize,
    reopen_missing: AtomicUsize,
    reopen_launched: AtomicUsize,
    reopen_registered: AtomicUsize,
    reopen_ended: AtomicUsize,
}

#[test]
fn generated_store_histories_preserve_one_winner_and_terminal_visibility() {
    let reach = StoreReachability::default();
    hegel::Hegel::new(|case| check_store_history(case, &reach))
        .settings(
            hegel::Settings::new()
                .test_cases(CAMPAIGN_CASES)
                .seed(Some(CAMPAIGN_SEED)),
        )
        .run();
    let histories = reach.histories.load(Ordering::Relaxed);
    assert!(histories as u64 >= CAMPAIGN_CASES);
    for (label, counter) in [
        ("launch collision", &reach.collision),
        ("stale save on launched row", &reach.stale_save),
        ("save after end", &reach.save_after_end),
        ("settle launched row", &reach.settle_launched),
        ("settle registered row", &reach.settle_registered),
        ("settle ended row again", &reach.settle_again),
        ("reopen with no row", &reach.reopen_missing),
        ("reopen launched row", &reach.reopen_launched),
        ("reopen registered row", &reach.reopen_registered),
        ("reopen ended row", &reach.reopen_ended),
    ] {
        let hits = counter.load(Ordering::Relaxed);
        println!(
            "{label}: {hits} hits across {histories} completed histories (configured {CAMPAIGN_CASES}, seed {CAMPAIGN_SEED:#x})"
        );
        assert!(hits > 0, "campaign never reached {label}");
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "A failed fixture action aborts this generated history at the failing step."
)]
fn check_store_history(case: hegel::TestCase, reach: &StoreReachability) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("provider.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let original = record("claude-local", "generated-conversation").unwrap();
        let attachment = attachment().unwrap();
        let launch = launch(StoredHarness::Claude);
        let binding = ProviderSessionBinding::new(CENTRAL_ID.parse().unwrap());
        let ending = ProviderSessionEnding::Settled {
            central_session_id: binding.central_session_id.clone(),
            settlement: StoredSessionSettlement::Ended {
                cause: StoredEndCause::GivenUp {},
                time: "2026-12-03T11:30:00.000Z".to_owned().try_into().unwrap(),
            },
        };
        let mut other_enrollment = attachment.clone();
        other_enrollment.enrollment_id = "019abcde-f001-7a23-8b45-6789abcdef66"
            .to_owned()
            .try_into()
            .unwrap();
        let mut model = ExpectedRow::Missing;
        let steps = case.draw(
            hegel::generators::integers::<u8>()
                .min_value(6)
                .max_value(24),
        );
        for step in 1..=steps {
            let action = match case.draw(hegel::generators::integers::<u8>().max_value(4)) {
                0 => StoreAction::Launch,
                1 => StoreAction::Save,
                2 => StoreAction::Settle,
                3 => StoreAction::Reopen,
                _ => StoreAction::StaleSave,
            };
            let now = i64::from(step) + 10;
            let before = model;
            match action {
                StoreAction::Launch => {
                    let result = store
                        .record_provider_launch(&original, &attachment, &launch)
                        .await;
                    if model == ExpectedRow::Missing {
                        result.unwrap();
                        model = ExpectedRow::Provisional;
                    } else {
                        assert!(matches!(
                            result,
                            Err(ProviderOperationStoreError::SessionIdCollision)
                        ));
                    }
                }
                StoreAction::Save => {
                    let result = store
                        .save_provider_registration(&original.target, &attachment, &binding, now)
                        .await;
                    if model == ExpectedRow::Provisional {
                        result.unwrap();
                        model = ExpectedRow::Visible;
                    } else {
                        assert!(matches!(
                            result,
                            Err(ProviderOperationStoreError::TransitionConflict)
                        ));
                    }
                }
                StoreAction::Settle => {
                    let settled = store
                        .settle_provider_registration(&original.target, &attachment, &ending, now)
                        .await
                        .unwrap();
                    assert_eq!(
                        settled,
                        matches!(model, ExpectedRow::Provisional | ExpectedRow::Visible)
                    );
                    if settled {
                        model = ExpectedRow::Final;
                    }
                }
                StoreAction::Reopen => {
                    store.close().await.unwrap();
                    store = ProviderOperationStore::open(&path).await.unwrap();
                }
                StoreAction::StaleSave => {
                    assert!(matches!(
                        store
                            .save_provider_registration(
                                &original.target,
                                &other_enrollment,
                                &binding,
                                now
                            )
                            .await,
                        Err(ProviderOperationStoreError::TransitionConflict)
                    ));
                }
            }
            assert_eq!(
                store
                    .session_record(&original.target)
                    .await
                    .unwrap()
                    .is_some(),
                model == ExpectedRow::Visible
            );
            let durable = store
                .provider_registration_state(&original.target)
                .await
                .unwrap();
            match model {
                ExpectedRow::Missing => assert_eq!(durable, None),
                ExpectedRow::Provisional => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Launched {
                        attachment: attachment.clone(),
                        launch: launch.clone()
                    })
                ),
                ExpectedRow::Visible => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Registered {
                        attachment: attachment.clone(),
                        binding: binding.clone()
                    })
                ),
                ExpectedRow::Final => assert_eq!(
                    durable,
                    Some(ProviderRegistrationState::Ended {
                        attachment: attachment.clone(),
                        ending: ending.clone()
                    })
                ),
            }
            // Count only after the equivalent store operation and readback pass.
            let reached = match (action, before) {
                (
                    StoreAction::Launch,
                    ExpectedRow::Provisional | ExpectedRow::Visible | ExpectedRow::Final,
                ) => &reach.collision,
                (StoreAction::Save, ExpectedRow::Final) => &reach.save_after_end,
                (StoreAction::Settle, ExpectedRow::Provisional) => &reach.settle_launched,
                (StoreAction::Settle, ExpectedRow::Visible) => &reach.settle_registered,
                (StoreAction::Settle, ExpectedRow::Final) => &reach.settle_again,
                (StoreAction::Reopen, ExpectedRow::Missing) => &reach.reopen_missing,
                (StoreAction::Reopen, ExpectedRow::Provisional) => &reach.reopen_launched,
                (StoreAction::Reopen, ExpectedRow::Visible) => &reach.reopen_registered,
                (StoreAction::Reopen, ExpectedRow::Final) => &reach.reopen_ended,
                (StoreAction::StaleSave, ExpectedRow::Provisional) => &reach.stale_save,
                _ => continue,
            };
            reached.fetch_add(1, Ordering::Relaxed);
        }
        store.close().await.unwrap();
        reach.histories.fetch_add(1, Ordering::Relaxed);
    });
}

include!("registration_phases_cases.rs");

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A rejected upsert must preserve the last accepted record on disk."
)]
async fn antigravity_session_upserts_preserve_the_original_account_pin() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let account_a = uuid::Uuid::parse_str("019abcde-f001-7a23-8b45-6789abcdef31")?;
    let account_b = uuid::Uuid::parse_str("019abcde-f001-7a23-8b45-6789abcdef32")?;
    let mut accepted = record("antigravity-local", "pinned-session")?;
    accepted.antigravity_account_id = Some(account_a);
    let mut store = ProviderOperationStore::open(&path).await?;
    store.record_session(&accepted).await?;
    store.close().await?;

    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.session_record(&accepted.target).await?.as_ref(),
        Some(&accepted)
    );
    accepted.updated_at_ms += 1;
    store.record_session(&accepted).await?;
    assert_eq!(
        store.session_record(&accepted.target).await?.as_ref(),
        Some(&accepted)
    );

    let mut rejected = accepted.clone();
    rejected.updated_at_ms += 1;
    rejected.antigravity_account_id = Some(account_b);
    assert!(matches!(
        store.record_session(&rejected).await,
        Err(ProviderOperationStoreError::SessionIdCollision)
    ));
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.session_record(&accepted.target).await?.as_ref(),
        Some(&accepted)
    );

    rejected.antigravity_account_id = None;
    assert!(matches!(
        store.record_session(&rejected).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_eq!(
        store.session_record(&accepted.target).await?.as_ref(),
        Some(&accepted)
    );
    store.close().await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A collision that changes either row is a test failure."
)]
async fn concurrent_launches_with_the_same_agent_id_leave_one_incumbent() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut claude_store = ProviderOperationStore::open(&path).await?;
    let mut cursor_store = ProviderOperationStore::open(&path).await?;
    let claude_record = record("claude-local", "shared-id")?;
    let cursor_record = record("cursor-local", "shared-id")?;
    let attachment = attachment()?;
    let claude_launch = launch(StoredHarness::Claude);
    let cursor_launch = launch(StoredHarness::Cursor);

    let (claude_save, cursor_save) = tokio::join!(
        claude_store.record_provider_launch(&claude_record, &attachment, &claude_launch),
        cursor_store.record_provider_launch(&cursor_record, &attachment, &cursor_launch),
    );
    assert!(matches!(
        (&claude_save, &cursor_save),
        (Ok(()), Err(ProviderOperationStoreError::SessionIdCollision))
            | (Err(ProviderOperationStoreError::SessionIdCollision), Ok(()))
    ));
    let (incumbent, incumbent_launch, collision) = if claude_save.is_ok() {
        (claude_record, claude_launch, cursor_record)
    } else {
        (cursor_record, cursor_launch, claude_record)
    };
    claude_store.close().await?;
    cursor_store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(matches!(
        store.record_session(&collision).await,
        Err(ProviderOperationStoreError::SessionIdCollision)
    ));
    assert_eq!(
        store.provider_registration_state(&collision.target).await?,
        None
    );
    assert_eq!(
        store.provider_registration_state(&incumbent.target).await?,
        Some(ProviderRegistrationState::Launched {
            attachment,
            launch: incumbent_launch
        })
    );
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Accepting invalid persisted columns is a test failure."
)]
async fn a_registered_phase_with_no_binding_is_an_invalid_record() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let record = record("claude-local", "incomplete-binding")?;
    store
        .record_provider_launch(&record, &attachment()?, &launch(StoredHarness::Claude))
        .await?;
    store.close().await?;

    let mut writer =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    let corrupted = sqlx::query("UPDATE provider_session_records SET registration_phase='registered', registration_launch_json=NULL")
        .execute(&mut writer).await?;
    assert_eq!(corrupted.rows_affected(), 1);
    writer.close().await?;

    let mut store = ProviderOperationStore::open(&path).await?;
    assert!(matches!(
        store.provider_registration_state(&record.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.session_record(&record.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.list_sessions(&record.target.endpoint).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions fail loudly on legacy scrub regressions while `?` surfaces setup errors."
)]
async fn upgrading_legacy_wal_provider_database_rescues_and_physically_scrubs_session_secret_bytes()
-> TestResult {
    use sqlx::{
        Connection, SqliteConnection,
        sqlite::{SqliteConnectOptions, SqliteJournalMode},
    };
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::tempdir()?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let path = root.path().join("provider-operations.sqlite");

    // Create a pre-drop WAL database by running all migrations EXCEPT the final drop-secret migration.
    let mut legacy = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    sqlx::query(
        "CREATE TABLE provider_operations (
            operation_id TEXT PRIMARY KEY NOT NULL,
            operation_kind TEXT NOT NULL,
            binding_json TEXT NOT NULL,
            target_service_id TEXT,
            target_endpoint_id TEXT,
            target_session_id TEXT,
            stage TEXT NOT NULL,
            effect TEXT NOT NULL,
            reconciliation_state TEXT NOT NULL,
            admitted_at_ms INTEGER NOT NULL,
            dispatched_at_ms INTEGER,
            terminal_at_ms INTEGER,
            updated_at_ms INTEGER NOT NULL,
            terminal_stop_reason TEXT
         )",
    )
    .execute(&mut legacy)
    .await?;
    sqlx::query(
        "CREATE TABLE provider_session_records (
            target_service_id TEXT NOT NULL,
            target_endpoint_id TEXT NOT NULL,
            target_session_id TEXT NOT NULL,
            working_directory TEXT NOT NULL,
            requested_policy_json TEXT NOT NULL,
            created_by_json TEXT NOT NULL,
            approver_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            resume_inputs_json TEXT,
            registration_phase TEXT,
            registration_attachment_json TEXT,
            registration_launch_json TEXT,
            central_session_id TEXT,
            central_secret_sealed BLOB,
            registration_ending_json TEXT,
            PRIMARY KEY (target_service_id, target_endpoint_id, target_session_id)
         )",
    )
    .execute(&mut legacy)
    .await?;
    sqlx::query(
        "CREATE TABLE _sqlx_migrations (
            version BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
         )",
    )
    .execute(&mut legacy)
    .await?;
    let migrator = sqlx::migrate!("./migrations");
    for migration in migrator.iter().filter(|m| m.version < 202612040001) {
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (?, ?, 1, ?, 1)",
        )
        .bind(migration.version)
        .bind(migration.description.as_ref())
        .bind(migration.checksum.as_ref())
        .execute(&mut legacy)
        .await?;
    }

    let central_id = "019abcde-f001-7a23-8b45-6789abcdef99";
    let marker_secret = b"LEGACY-SESSION-CIPHERTEXT-MARKER-5544332211".to_vec();
    let attachment_json = serde_json::json!({
        "machine_id": "019abcde-f001-7a23-8b45-6789abcdef21",
        "organization_id": "019abcde-f001-7a23-8b45-6789abcdef22",
        "enrollment_id": "019abcde-f001-7a23-8b45-6789abcdef23",
        "workspace_id": "019abcde-f001-7a23-8b45-6789abcdef24",
    })
    .to_string();
    sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id, target_endpoint_id, target_session_id,
            working_directory, requested_policy_json, created_by_json, approver_json,
            updated_at_ms, registration_phase, registration_attachment_json,
            central_session_id, central_secret_sealed
         ) VALUES (?, 'claude-local', 'legacy-scrub-sess', '/project', '{}', '{}', '{}', 100, 'registered', ?, ?, ?)",
    )
    .bind(SERVICE_ID)
    .bind(&attachment_json)
    .bind(central_id)
    .bind(&marker_secret)
    .execute(&mut legacy)
    .await?;
    legacy.close().await?;

    // Open via ProviderOperationStore: rescues into credentials.sqlite, drops column, and scrubs WAL + pages.
    let upgraded = ProviderOperationStore::open(&path).await?;
    upgraded.close().await?;

    let mut creds =
        switchboard_credentials_store::CredentialsStore::open_in_directory(root.path()).await?;
    let rescued = creds
        .lookup_session_credential_by_central_id(&central_id.to_owned().try_into()?)
        .await?
        .expect("legacy provider secret must be rescued into credentials.sqlite");
    assert_eq!(rescued.sealed_secret(), marker_secret.as_slice());
    creds.close().await?;

    let main_bytes = std::fs::read(&path)?;
    assert!(
        !main_bytes
            .windows(marker_secret.len())
            .any(|window| window == marker_secret.as_slice()),
        "legacy session ciphertext must be physically scrubbed from provider-operations.sqlite"
    );
    let wal_path = root.path().join("provider-operations.sqlite-wal");
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path)?;
        assert!(
            !wal_bytes
                .windows(marker_secret.len())
                .any(|window| window == marker_secret.as_slice()),
            "legacy session ciphertext must be physically scrubbed from provider-operations.sqlite-wal"
        );
    }
    Ok(())
}
use codex_router_secret_store::{
    data_key_custody::PooledCredentialDataKey,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
    test_support::MemoryDataKeyCustody,
};

/// `mac-cutover/DEL-15` (G6): the read directory finds a session by its provider session id
/// alone. A recorded session is found with its endpoint; a launch still waiting on Central is
/// withheld like any read outside the registered scope; an unknown id is not found.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "A wrong lookup is a test failure."
)]
async fn a_session_is_found_by_its_provider_session_id_alone() -> TestResult {
    let root = tempfile::tempdir()?;
    let mut store =
        ProviderOperationStore::open(&root.path().join("provider-operations.sqlite")).await?;
    let local = record("claude-local", "local-only")?;
    store.record_session(&local).await?;
    let launched = record("claude-local", "still-launching")?;
    store
        .record_provider_launch(&launched, &attachment()?, &launch(StoredHarness::Claude))
        .await?;

    let read_id = |text: &str| text.parse::<workspace_ids::SessionId>();
    assert_eq!(
        store.session_target(&read_id("local-only")?).await?,
        Some(local.target.clone())
    );
    assert_eq!(
        store.session_target(&read_id("still-launching")?).await?,
        None
    );
    assert_eq!(
        store.session_target(&read_id("no-such-session")?).await?,
        None
    );
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check registration phase and read-scope boundaries."
)]
async fn delegate_parent_and_central_target_follow_registration_visibility() -> TestResult {
    use switchboard_session_store::StoredDelegateParent;
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let attachment = attachment()?;
    let child = record("codex-local", "child")?;
    let binding = ProviderSessionBinding::new(CENTRAL_ID.parse()?);
    let parent =
        "019abcde-f001-7a23-8b45-6789abcdef29".parse::<workspace_ids::CentralSessionId>()?;
    let mut launch = launch(StoredHarness::Codex);
    launch.creator = ProviderRegistrationCreator::Session {
        central_session_id: parent.clone(),
    };
    assert_eq!(store.delegate_parent(&child.target).await?, None);
    store
        .record_provider_launch(&child, &attachment, &launch)
        .await?;
    assert_eq!(store.delegate_parent(&child.target).await?, None);
    store
        .save_provider_registration(&child.target, &attachment, &binding, 11)
        .await?;
    store.close().await?;
    let mut store = ProviderOperationStore::open(&path).await?;
    let machine = &attachment.machine_id;
    assert_eq!(
        store
            .session_target_by_central_id(&binding.central_session_id, machine)
            .await?,
        Some(child.target.clone())
    );
    assert_eq!(
        store.session_target_by_central_id(&parent, machine).await?,
        None
    );
    assert_eq!(
        store
            .session_target_by_central_id(&binding.central_session_id, &SERVICE_ID.parse()?)
            .await?,
        None
    );
    assert_eq!(
        store.delegate_parent(&child.target).await?,
        Some(StoredDelegateParent::RemoteCentralSession(parent))
    );
    store.restrict_registered_reads(|_, _| false);
    assert_eq!(
        store
            .session_target_by_central_id(&binding.central_session_id, machine)
            .await?,
        None
    );
    assert_eq!(store.delegate_parent(&child.target).await?, None);
    store.restrict_registered_reads(|_, _| true);
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    sqlx::query("UPDATE provider_session_records SET parent_central_session_id='invalid'")
        .execute(&mut db)
        .await?;
    assert!(matches!(
        store.delegate_parent(&child.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions check typed creator resolution."
)]
async fn local_parent_must_share_service_and_human_text_never_changes_identity() -> TestResult {
    use switchboard_session_store::StoredDelegateParent;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sessions.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let mut child = record("codex-local", "delegate")?;
    child.created_by = ProviderIdentity::try_human(format!("central-parent:{CENTRAL_ID}"))?;
    store.record_session(&child).await?;
    assert!(matches!(
        store.delegate_parent(&child.target).await?,
        Some(StoredDelegateParent::Human { .. })
    ));
    let mut parent = record("claude-local", "parent")?.target;
    child.created_by = ProviderIdentity::Session(parent.clone());
    child.target.session_id = "second-child".to_owned().try_into()?;
    store.record_session(&child).await?;
    assert_eq!(
        store.delegate_parent(&child.target).await?,
        Some(StoredDelegateParent::LocalSession(parent.clone()))
    );
    parent.endpoint.service_id = CENTRAL_ID.to_owned().try_into()?;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    sqlx::query("UPDATE provider_session_records SET created_by_json=? WHERE target_session_id='second-child'")
        .bind(serde_json::to_string(&ProviderIdentity::Session(parent))?).execute(&mut db).await?;
    assert!(matches!(
        store.delegate_parent(&child.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    Ok(())
}
