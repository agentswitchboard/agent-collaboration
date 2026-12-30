use super::{MACHINE_LOCAL_DATABASE, MachineLocalStore};

#[tokio::test]
async fn opening_and_reopening_the_core_file_has_no_machine_identity_table() {
    let root = tempfile::tempdir().unwrap();
    let machine_local = root.path().join(MACHINE_LOCAL_DATABASE);
    MachineLocalStore::open(&machine_local)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();

    let mut reopened = MachineLocalStore::open(&machine_local).await.unwrap();
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(reopened.connection_mut().await.unwrap())
            .await
            .unwrap();
    reopened.close().await.unwrap();

    assert_eq!(
        tables,
        [
            "_sqlx_migrations",
            "daemon_peer_generation",
            "inbox_messages",
            "outbox_items",
            "pending_session_admissions",
            "schedule_run_attempts",
            "workspace_defaults"
        ]
    );
    assert!(!root.path().join("provider-operations.sqlite").exists());
}

const ENROLLMENT_MIGRATION: i64 = 20261123000001;
const IDENTITY_TIME: i64 = 1_795_000_000_123;

async fn assert_current_migrations_without_secrets(store: &mut MachineLocalStore) {
    let (migration_count, last_migration): (i64, Option<i64>) =
        sqlx::query_as("SELECT count(*), max(version) FROM _sqlx_migrations")
            .fetch_one(store.connection_mut().await.unwrap())
            .await
            .unwrap();
    assert_eq!(
        (migration_count, last_migration),
        (18, Some(20261228000001))
    );
    let caller_index: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_index_info('outbox_items_by_caller') ORDER BY seqno",
    )
    .fetch_all(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(
        caller_index,
        ["caller_json", "created_at", "request_id"],
        "a caller's own writes are read by caller in creation order, not by a table scan"
    );
    let identity_table: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity'",
    )
    .fetch_one(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(identity_table, 0);
    let expiry_column: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_info('inbox_messages') WHERE name = 'expires_at'",
    )
    .fetch_one(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    assert_eq!(expiry_column, 1);
}

#[tokio::test]
async fn a_fresh_core_database_applies_current_migrations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = MachineLocalStore::open(&path).await.unwrap();

    assert_current_migrations_without_secrets(&mut store).await;
}

#[tokio::test]
async fn a_core_database_with_four_migrations_rescues_its_machine_into_credentials_on_upgrade() {
    use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
    use std::borrow::Cow;
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut old_connection = SqliteConnection::connect_with(&options).await.unwrap();
    let old_migrations = Migrator {
        migrations: Cow::Owned(
            super::MIGRATOR
                .iter()
                .filter(|migration| migration.version < ENROLLMENT_MIGRATION)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert_eq!(old_migrations.iter().count(), 4);
    old_migrations.run(&mut old_connection).await.unwrap();
    let machine = "019a0000-0000-7000-8000-000000000005";
    sqlx::query(
        "INSERT INTO machine_identity (machine_id, created_at, updated_at) VALUES (?, ?, ?)",
    )
    .bind(machine)
    .bind(IDENTITY_TIME)
    .bind(IDENTITY_TIME)
    .execute(&mut old_connection)
    .await
    .unwrap();
    old_connection.close().await.unwrap();

    let mut upgraded = MachineLocalStore::open(&path).await.unwrap();
    assert_current_migrations_without_secrets(&mut upgraded).await;
    upgraded.close().await.unwrap();

    let reopened =
        switchboard_credentials_store::load_or_create_machine_id(root.path(), IDENTITY_TIME + 1)
            .await
            .unwrap();
    assert_eq!(reopened.as_str(), machine);
}

#[tokio::test]
async fn upgrading_legacy_wal_machine_database_rescues_and_physically_scrubs_enrollment_bytes() {
    use sqlx::{
        Connection, SqliteConnection,
        migrate::Migrator,
        sqlite::{SqliteConnectOptions, SqliteJournalMode},
    };
    use std::borrow::Cow;
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    let mut old_connection = SqliteConnection::connect_with(&options).await.unwrap();
    let pre_drop = Migrator {
        migrations: Cow::Owned(
            super::MIGRATOR
                .iter()
                .filter(|migration| migration.version < 20261204000001)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    pre_drop.run(&mut old_connection).await.unwrap();
    let machine = "019a0000-0000-7000-8000-000000000009";
    let org_id = "019a0000-0000-7000-8000-000000000010";
    let enrollment_id = "019a0000-0000-7000-8000-000000000011";
    let enrollment_json = serde_json::json!({
        "state": "active",
        "organizationId": org_id,
        "deployment": "https://switchboard.example",
        "enrollmentId": enrollment_id,
    })
    .to_string();
    let mut marker_secret = vec![1u8];
    marker_secret.extend_from_slice(b"LEGACY-ENROLLMENT-CIPHERTEXT-MARKER-99887766");
    sqlx::query(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, 2, ?, ?, ?, ?)",
    )
    .bind(machine)
    .bind(&enrollment_json)
    .bind(&marker_secret)
    .bind(IDENTITY_TIME)
    .bind(IDENTITY_TIME)
    .execute(&mut old_connection)
    .await
    .unwrap();
    old_connection.close().await.unwrap();

    let mut upgraded = MachineLocalStore::open(&path).await.unwrap();
    assert_current_migrations_without_secrets(&mut upgraded).await;
    upgraded.close().await.unwrap();

    // Rescued bytes exist in 0600 credentials.sqlite.
    let mut creds = switchboard_credentials_store::CredentialsStore::open_in_directory(root.path())
        .await
        .unwrap();
    let row = creds
        .read_enrollment_row(&machine.parse().unwrap())
        .await
        .unwrap();
    assert!(matches!(
        row,
        switchboard_credentials_store::StoredEnrollmentRow::Active { generation: 2, sealed, .. }
            if sealed == marker_secret
    ));
    creds.close().await.unwrap();

    // Physically scrubbed from machine_local.sqlite and its WAL file.
    let main_bytes = std::fs::read(&path).unwrap();
    assert!(
        !main_bytes
            .windows(marker_secret.len())
            .any(|window| window == marker_secret.as_slice()),
        "legacy enrollment ciphertext must be physically scrubbed from machine_local.sqlite"
    );
    let wal_path = root.path().join("machine_local.sqlite-wal");
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(
            !wal_bytes
                .windows(marker_secret.len())
                .any(|window| window == marker_secret.as_slice()),
            "legacy enrollment ciphertext must be physically scrubbed from machine_local.sqlite-wal"
        );
    }
}

async fn rollback_journal_database(path: &std::path::Path) -> sqlx::SqliteConnection {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .pragma("auto_vacuum", "INCREMENTAL");
    let mut connection = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::query("PRAGMA user_version = 0")
        .execute(&mut connection)
        .await
        .unwrap();
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(mode, "delete");
    connection
}

#[tokio::test]
async fn first_open_retries_wal_promotion_after_another_connection_releases_its_reservation() {
    use sqlx::Connection;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut blocker = rollback_journal_database(&path).await;
    let mut reading = blocker.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let _: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema")
        .fetch_one(&mut *reading)
        .await
        .unwrap();

    let (saw_busy, at_retry) = tokio::sync::oneshot::channel();
    let mut first = std::pin::pin!(MachineLocalStore::open_with_busy_callback(&path, || {
        saw_busy.send(()).unwrap();
    }));
    tokio::select! {
        biased;
        arrived = at_retry => arrived.expect("the first connect reached its BUSY retry"),
        opened = &mut first => panic!("first open returned before retry: {:?}", opened.err()),
    }
    reading.rollback().await.unwrap();

    let (first, second) = tokio::join!(first, MachineLocalStore::open(&path));
    first.unwrap().close().await.unwrap();
    second.unwrap().close().await.unwrap();
}

#[tokio::test]
async fn an_exclusive_database_exhausts_the_open_budget_and_returns_sqlite_busy() {
    use crate::MachineLocalStoreError;
    use sqlx::Connection;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut blocker = rollback_journal_database(&path).await;
    let exclusive = blocker.begin_with("BEGIN EXCLUSIVE").await.unwrap();
    let first_busy = std::cell::Cell::new(false);
    let result = MachineLocalStore::open_with_busy_callback(&path, || first_busy.set(true)).await;

    assert!(
        first_busy.get(),
        "the sole open error was classified as retryable BUSY"
    );
    assert!(matches!(
        result,
        Err(MachineLocalStoreError::Database(sqlx::Error::Database(error)))
            if error.code().as_deref() == Some("5")
    ));
    exclusive.rollback().await.unwrap();
}

#[tokio::test]
async fn legacy_scrub_fails_closed_when_wal_checkpoint_is_busy_and_retries_on_next_open() {
    use sqlx::{
        Connection, SqliteConnection,
        migrate::Migrator,
        sqlite::{SqliteConnectOptions, SqliteJournalMode},
    };
    use std::borrow::Cow;
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    let mut old_connection = SqliteConnection::connect_with(&options).await.unwrap();
    let pre_drop = Migrator {
        migrations: Cow::Owned(
            super::MIGRATOR
                .iter()
                .filter(|migration| migration.version < 20261204000001)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    pre_drop.run(&mut old_connection).await.unwrap();
    let machine = "019a0000-0000-7000-8000-000000000099";
    let org_id = "019a0000-0000-7000-8000-000000000100";
    let enrollment_id = "019a0000-0000-7000-8000-000000000101";
    let enrollment_json = serde_json::json!({
        "state": "active",
        "organizationId": org_id,
        "deployment": "https://switchboard.example",
        "enrollmentId": enrollment_id,
    })
    .to_string();
    let mut marker_secret = vec![1u8];
    marker_secret.extend_from_slice(b"BUSY-WAL-SCRUB-RETRY-MARKER-55443322");
    sqlx::query(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, 3, ?, ?, ?, ?)",
    )
    .bind(machine)
    .bind(&enrollment_json)
    .bind(&marker_secret)
    .bind(IDENTITY_TIME)
    .bind(IDENTITY_TIME)
    .execute(&mut old_connection)
    .await
    .unwrap();

    old_connection.close().await.unwrap();

    // Hold a live WAL read snapshot on a separate connection so PRAGMA wal_checkpoint(TRUNCATE)
    // returns busy = 1 after the DROP TABLE migration commits.
    let mut pinned_reader = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(false)
            .read_only(true),
    )
    .await
    .unwrap();
    sqlx::query("BEGIN DEFERRED")
        .execute(&mut pinned_reader)
        .await
        .unwrap();
    let _: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master")
        .fetch_one(&mut pinned_reader)
        .await
        .unwrap();

    let Err(err) = MachineLocalStore::open(&path).await else {
        panic!("open must fail closed when WAL checkpoint truncate is busy");
    };
    assert!(
        matches!(
            err,
            crate::MachineLocalStoreError::Database(sqlx::Error::Protocol(_))
        ),
        "expected protocol error from busy WAL checkpoint, got: {err:?}"
    );

    // Durable scrub-pending marker (PRAGMA user_version = 1) must be persisted.
    sqlx::query("ROLLBACK")
        .execute(&mut pinned_reader)
        .await
        .unwrap();
    let pending_marker: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut pinned_reader)
        .await
        .unwrap();
    assert_eq!(pending_marker, 1);
    pinned_reader.close().await.unwrap();

    // Once the blocking reader closes, the next open retries the scrub, clears user_version,
    // and leaves zero legacy ciphertext bytes on disk.
    let mut upgraded = MachineLocalStore::open(&path).await.unwrap();
    let cleared_marker: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(upgraded.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert_eq!(cleared_marker, 0);
    assert_current_migrations_without_secrets(&mut upgraded).await;
    upgraded.close().await.unwrap();

    let main_bytes = std::fs::read(&path).unwrap();
    assert!(
        !main_bytes
            .windows(marker_secret.len())
            .any(|window| window == marker_secret.as_slice()),
        "legacy ciphertext must be physically scrubbed from machine_local.sqlite after retry"
    );
    let wal_path = root.path().join("machine_local.sqlite-wal");
    if let Ok(wal_bytes) = std::fs::read(&wal_path) {
        assert!(
            !wal_bytes
                .windows(marker_secret.len())
                .any(|window| window == marker_secret.as_slice()),
            "legacy ciphertext must be physically scrubbed from machine_local.sqlite-wal after retry"
        );
    }
}

#[path = "inbox_wake_not_known_migration_test.rs"]
mod wake_not_known_migration_test;

#[path = "inbox_sender_migration_test.rs"]
mod sender_migration_test;

impl MachineLocalStore {
    pub(crate) async fn force_full_on(&mut self, action: &'static str) {
        let db = self.connection_mut().await.unwrap();
        self.page_limit = Some(
            sqlite_storage_maintenance::full_disk_fixture::cap_write(db, action)
                .await
                .unwrap(),
        );
    }

    pub(crate) async fn release_full_disk(&mut self) {
        self.page_limit = None;
        let db = self.connection_mut().await.unwrap();
        sqlite_storage_maintenance::full_disk_fixture::lift_cap_and_check_rollback(db)
            .await
            .unwrap();
    }
}
