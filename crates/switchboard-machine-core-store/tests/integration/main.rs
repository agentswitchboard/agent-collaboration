//! Integration tests for `switchboard-machine-core-store` upgrade hygiene.

use std::os::unix::fs::PermissionsExt as _;

use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_credentials_store::{CREDENTIALS_DATABASE, CredentialsStore, StoredEnrollmentRow};
use switchboard_machine_core_store::{MACHINE_LOCAL_DATABASE, MachineLocalStore};
use uuid::Uuid;
use workspace_ids::MachineId;

#[tokio::test]
async fn opening_legacy_machine_local_rescues_enrollment_into_0600_credentials_and_drops_table() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let machine_db = root.path().join(MACHINE_LOCAL_DATABASE);
    let machine_id: MachineId = Uuid::now_v7().to_string().parse().expect("machine id");
    let org_id = Uuid::now_v7().to_string();
    let enrollment_id = Uuid::now_v7().to_string();
    let now_ms = 1_795_000_000_123_i64;

    // Seed a pre-upgrade machine_local.sqlite by applying every historical migration
    // prior to 20261204000001_drop_machine_identity.sql, then inserting a live row.
    let pre_drop_migrations = tempfile::tempdir().expect("pre-drop migrations dir");
    let migrations_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(&migrations_src).expect("read migrations dir") {
        let entry = entry.expect("dir entry");
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("20261204000001_") {
            continue;
        }
        std::fs::copy(entry.path(), pre_drop_migrations.path().join(name))
            .expect("copy pre-drop migration");
    }
    let mut legacy = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&machine_db)
            .create_if_missing(true),
    )
    .await
    .expect("open legacy db");
    let legacy_migrator = sqlx::migrate::Migrator::new(pre_drop_migrations.path())
        .await
        .expect("load pre-drop migrator");
    legacy_migrator
        .run_direct(None, &mut legacy, false)
        .await
        .expect("apply pre-drop migrations");
    let enrollment_json = serde_json::json!({
        "state": "active",
        "organizationId": org_id,
        "deployment": "https://switchboard.example/",
        "enrollmentId": enrollment_id,
    })
    .to_string();
    let mut sealed = vec![1u8];
    sealed.extend_from_slice(&[0x55; 32]);
    sqlx::query(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, 1, ?, ?, ?, ?)",
    )
    .bind(machine_id.as_str())
    .bind(&enrollment_json)
    .bind(&sealed)
    .bind(now_ms)
    .bind(now_ms)
    .execute(&mut legacy)
    .await
    .expect("seed legacy row");
    legacy.close().await.expect("close legacy");

    // Open through MachineLocalStore: rescues into credentials.sqlite, then drops machine_identity.
    let store = MachineLocalStore::open(&machine_db)
        .await
        .expect("upgrade machine_local.sqlite");
    store.close().await.expect("close upgraded store");

    // Verify machine_local.sqlite has ZERO machine_identity table remaining.
    let mut verify = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&machine_db)
            .read_only(true),
    )
    .await
    .expect("reopen machine_local");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity'",
    )
    .fetch_one(&mut verify)
    .await
    .expect("query sqlite_master");
    verify.close().await.expect("close verify");
    assert_eq!(remaining, 0);

    // Verify credentials.sqlite is 0600 and holds the rescued row.
    let credentials_db = root.path().join(CREDENTIALS_DATABASE);
    let mode = std::fs::symlink_metadata(&credentials_db)
        .expect("credentials metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let mut creds = CredentialsStore::open(&credentials_db)
        .await
        .expect("open credentials");
    let row = creds
        .read_enrollment_row(&machine_id)
        .await
        .expect("read rescued enrollment");
    assert!(matches!(
        row,
        StoredEnrollmentRow::Active { generation: 1, sealed: ref bytes, .. } if bytes == &sealed
    ));
    creds.close().await.expect("close creds");
}

mod outbox_notify_sender_upgrade;
mod pending_session_admissions;
mod unseen_messages_upgrade;
mod workspace_defaults;

mod damaged_rows;
