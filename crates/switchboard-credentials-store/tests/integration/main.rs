//! Integration tests for `switchboard-credentials-store` legacy upgrades and privacy.
#![expect(
    clippy::expect_used,
    reason = "Integration tests fail loudly on unexpected setup or database errors."
)]

mod identity_race;

use std::os::unix::fs::PermissionsExt;

use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, CredentialsStore, EnrollmentRowChange, EnrollmentRowWrite,
    MachineEnrollmentMetadataRow, SessionCredentialWrite, StoredCredentialHarness,
    StoredEnrollmentRow, load_or_create_machine_id, read_machine_enrollment_row_in_directory,
    rescue_legacy_machine_identity_from_path, rescue_legacy_provider_secrets_from_path,
};
use uuid::Uuid;
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

const NOW_MS: i64 = 1_764_000_000_000;

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir permissions");
    dir
}

#[tokio::test]
async fn rescues_legacy_machine_identity_and_provider_secrets_losslessly() {
    let dir = private_dir();
    let legacy_machine_db = dir.path().join("machine_local.sqlite");
    let legacy_provider_db = dir.path().join("provider-operations.sqlite");

    let machine_id: MachineId = Uuid::now_v7().to_string().parse().expect("machine id");
    let org_id = Uuid::now_v7().to_string();
    let enrollment_id = Uuid::now_v7().to_string();
    let workspace_id = Uuid::now_v7().to_string();
    let central_id = CentralSessionId::try_from(Uuid::now_v7().to_string()).expect("central id");
    let service_id = Uuid::now_v7().to_string();

    // Seed legacy machine_local.sqlite with machine_identity + enrollment_sealed.
    let mut machine_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_machine_db)
            .create_if_missing(true),
    )
    .await
    .expect("create legacy machine db");
    sqlx::query(
        "CREATE TABLE machine_identity (
            machine_id TEXT PRIMARY KEY NOT NULL,
            enrollment_generation INTEGER NOT NULL DEFAULT 0,
            enrollment_json TEXT,
            enrollment_sealed BLOB,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         )",
    )
    .execute(&mut machine_conn)
    .await
    .expect("create legacy table");
    let enrollment_json = serde_json::json!({
        "state": "active",
        "organizationId": org_id,
        "deployment": "https://switchboard.example",
        "enrollmentId": enrollment_id,
    })
    .to_string();
    let mut sealed_enrollment = vec![1u8];
    sealed_enrollment.extend_from_slice(&[0xAB; 32]);
    sqlx::query(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, 1, ?, ?, ?, ?)",
    )
    .bind(machine_id.as_str())
    .bind(&enrollment_json)
    .bind(&sealed_enrollment)
    .bind(NOW_MS)
    .bind(NOW_MS)
    .execute(&mut machine_conn)
    .await
    .expect("seed legacy machine identity");
    machine_conn.close().await.expect("close legacy machine db");

    // Read-only fallback before migration sees legacy machine_identity.
    let pre_upgrade = read_machine_enrollment_row_in_directory(dir.path())
        .await
        .expect("pre-upgrade read");
    assert!(matches!(
        pre_upgrade,
        MachineEnrollmentMetadataRow::Found { machine_id: ref found, .. } if found == &machine_id
    ));

    // Seed legacy provider-operations.sqlite with central_secret_sealed.
    let mut provider_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_provider_db)
            .create_if_missing(true),
    )
    .await
    .expect("create legacy provider db");
    sqlx::query(
        "CREATE TABLE provider_session_records (
            target_service_id TEXT NOT NULL,
            target_endpoint_id TEXT NOT NULL,
            target_session_id TEXT NOT NULL,
            registration_phase TEXT,
            registration_attachment_json TEXT,
            central_session_id TEXT,
            central_secret_sealed BLOB,
            updated_at_ms INTEGER NOT NULL
         )",
    )
    .execute(&mut provider_conn)
    .await
    .expect("create legacy provider table");
    let attachment_json = serde_json::json!({
        "machine_id": machine_id.as_str(),
        "organization_id": org_id,
        "enrollment_id": enrollment_id,
        "workspace_id": workspace_id,
    })
    .to_string();
    let sealed_session = b"legacy-sealed-session-secret".to_vec();
    sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id, target_endpoint_id, target_session_id,
            registration_phase, registration_attachment_json,
            central_session_id, central_secret_sealed, updated_at_ms
         ) VALUES (?, 'claude-local', 'legacy-claude-1', 'registered', ?, ?, ?, ?)",
    )
    .bind(&service_id)
    .bind(&attachment_json)
    .bind(central_id.as_str())
    .bind(&sealed_session)
    .bind(NOW_MS)
    .execute(&mut provider_conn)
    .await
    .expect("seed legacy provider row");
    provider_conn
        .close()
        .await
        .expect("close legacy provider db");

    // Rescue both into credentials.sqlite.
    assert!(
        rescue_legacy_machine_identity_from_path(&legacy_machine_db)
            .await
            .expect("rescue machine identity")
    );
    assert_eq!(
        rescue_legacy_provider_secrets_from_path(&legacy_provider_db)
            .await
            .expect("rescue provider secrets"),
        1
    );

    // Verify credentials.sqlite permissions and both rescued records.
    let credentials_path = dir.path().join(CREDENTIALS_DATABASE);
    let mode = std::fs::symlink_metadata(&credentials_path)
        .expect("credentials metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    let loaded_id = load_or_create_machine_id(dir.path(), NOW_MS + 100)
        .await
        .expect("load rescued machine id");
    assert_eq!(loaded_id, machine_id);

    let mut store = CredentialsStore::open(&credentials_path)
        .await
        .expect("open credentials store");
    let row = store
        .read_enrollment_row(&machine_id)
        .await
        .expect("read rescued enrollment");
    assert!(matches!(
        row,
        StoredEnrollmentRow::Active { generation: 1, sealed, .. } if sealed == sealed_enrollment
    ));

    let session_cred = store
        .lookup_session_credential_by_central_id(&central_id)
        .await
        .expect("lookup rescued session credential")
        .expect("present");
    assert_eq!(session_cred.agent_program, StoredCredentialHarness::Claude);
    assert_eq!(session_cred.sealed_secret(), sealed_session.as_slice());
    assert_eq!(session_cred.agent_session_id.as_str(), "legacy-claude-1");
    store.close().await.expect("close");

    // Re-running legacy rescue is idempotent when destination already matches identically.
    assert!(
        !rescue_legacy_machine_identity_from_path(&legacy_machine_db)
            .await
            .expect("idempotent machine identity rescue")
    );
    assert_eq!(
        rescue_legacy_provider_secrets_from_path(&legacy_provider_db)
            .await
            .expect("idempotent provider secret rescue"),
        0
    );
}

#[tokio::test]
async fn legacy_rescue_fails_closed_on_corrupt_source_and_destination_conflicts() {
    let dir = private_dir();
    let legacy_machine_db = dir.path().join("machine_local.sqlite");
    let legacy_provider_db = dir.path().join("provider-operations.sqlite");

    // Case 1: Partial enrollment schema (missing enrollment_sealed column) must fail closed.
    let mut partial_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_machine_db)
            .create_if_missing(true),
    )
    .await
    .expect("create partial legacy machine db");
    sqlx::query(
        "CREATE TABLE machine_identity (
            machine_id TEXT PRIMARY KEY NOT NULL,
            enrollment_generation INTEGER NOT NULL DEFAULT 0,
            enrollment_json TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         )",
    )
    .execute(&mut partial_conn)
    .await
    .expect("create partial table");
    partial_conn.close().await.expect("close partial db");

    let err = rescue_legacy_machine_identity_from_path(&legacy_machine_db)
        .await
        .expect_err("partial enrollment schema must fail closed");
    assert!(
        matches!(
            err,
            switchboard_credentials_store::CredentialsStoreError::LegacyMigrationCorrupt(_)
        ),
        "unexpected error: {err:?}"
    );

    // Case 2: Corrupt provider secret row (invalid attachment JSON) must fail closed.
    let mut bad_provider_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_provider_db)
            .create_if_missing(true),
    )
    .await
    .expect("create corrupt legacy provider db");
    sqlx::query(
        "CREATE TABLE provider_session_records (
            target_service_id TEXT NOT NULL,
            target_endpoint_id TEXT NOT NULL,
            target_session_id TEXT NOT NULL,
            registration_phase TEXT,
            registration_attachment_json TEXT,
            central_session_id TEXT,
            central_secret_sealed BLOB,
            updated_at_ms INTEGER NOT NULL
         )",
    )
    .execute(&mut bad_provider_conn)
    .await
    .expect("create provider table");
    sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id, target_endpoint_id, target_session_id,
            registration_phase, registration_attachment_json,
            central_session_id, central_secret_sealed, updated_at_ms
         ) VALUES (?, 'claude-local', 'legacy-bad-1', 'registered', '{not-json', ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(Uuid::now_v7().to_string())
    .bind(b"legacy-sealed-corrupt".as_slice())
    .bind(NOW_MS)
    .execute(&mut bad_provider_conn)
    .await
    .expect("seed corrupt row");
    bad_provider_conn
        .close()
        .await
        .expect("close corrupt provider db");

    let err = rescue_legacy_provider_secrets_from_path(&legacy_provider_db)
        .await
        .expect_err("corrupt legacy provider secret must fail closed");
    assert!(
        matches!(
            err,
            switchboard_credentials_store::CredentialsStoreError::LegacyMigrationCorrupt(_)
        ),
        "unexpected error: {err:?}"
    );

    // Case 3: Destination conflict on existing machine_id must fail closed instead of silently skipping.
    let conflict_dir = private_dir();
    let existing_id = load_or_create_machine_id(conflict_dir.path(), NOW_MS)
        .await
        .expect("mint existing machine id");
    let other_id: MachineId = Uuid::now_v7().to_string().parse().expect("other id");
    assert_ne!(existing_id, other_id);
    let conflict_legacy_db = conflict_dir.path().join("machine_local.sqlite");
    let mut conflict_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&conflict_legacy_db)
            .create_if_missing(true),
    )
    .await
    .expect("create conflicting legacy db");
    sqlx::query(
        "CREATE TABLE machine_identity (
            machine_id TEXT PRIMARY KEY NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         )",
    )
    .execute(&mut conflict_conn)
    .await
    .expect("create table");
    sqlx::query(
        "INSERT INTO machine_identity (machine_id, created_at, updated_at) VALUES (?, ?, ?)",
    )
    .bind(other_id.as_str())
    .bind(NOW_MS)
    .bind(NOW_MS)
    .execute(&mut conflict_conn)
    .await
    .expect("seed different machine id");
    conflict_conn.close().await.expect("close conflict db");

    let err = rescue_legacy_machine_identity_from_path(&conflict_legacy_db)
        .await
        .expect_err("conflicting machine identity must fail closed");
    assert!(
        matches!(
            err,
            switchboard_credentials_store::CredentialsStoreError::LegacyMigrationConflict(_)
        ),
        "unexpected error: {err:?}"
    );
}

#[tokio::test]
async fn legacy_rescue_accepts_credentials_store_already_advanced_ahead_of_legacy_files() {
    let dir = private_dir();
    let legacy_machine_db = dir.path().join("machine_local.sqlite");
    let legacy_provider_db = dir.path().join("provider-operations.sqlite");
    let credentials_db = dir.path().join(CREDENTIALS_DATABASE);

    let machine_id: MachineId = Uuid::now_v7().to_string().parse().expect("machine id");
    let org_id = Uuid::now_v7().to_string();
    let enrollment_id = Uuid::now_v7().to_string();
    let workspace_id: WorkspaceId = Uuid::now_v7().to_string().parse().expect("workspace id");
    let central_id = CentralSessionId::try_from(Uuid::now_v7().to_string()).expect("central id");
    let service_id = Uuid::now_v7().to_string();

    // Seed legacy machine_local.sqlite at enrollment_generation = 0 (pre-enroll).
    let mut machine_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_machine_db)
            .create_if_missing(true),
    )
    .await
    .expect("create legacy machine db");
    sqlx::query(
        "CREATE TABLE machine_identity (
            machine_id TEXT PRIMARY KEY NOT NULL,
            enrollment_generation INTEGER NOT NULL DEFAULT 0,
            enrollment_json TEXT,
            enrollment_sealed BLOB,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         )",
    )
    .execute(&mut machine_conn)
    .await
    .expect("create legacy machine table");
    sqlx::query(
        "INSERT INTO machine_identity (
            machine_id, enrollment_generation, enrollment_json, enrollment_sealed, created_at, updated_at
         ) VALUES (?, 0, NULL, NULL, ?, ?)",
    )
    .bind(machine_id.as_str())
    .bind(NOW_MS)
    .bind(NOW_MS)
    .execute(&mut machine_conn)
    .await
    .expect("seed legacy machine row");
    machine_conn.close().await.expect("close legacy machine db");

    // Seed legacy provider-operations.sqlite at secret_generation = 1.
    let mut provider_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_provider_db)
            .create_if_missing(true),
    )
    .await
    .expect("create legacy provider db");
    sqlx::query(
        "CREATE TABLE provider_session_records (
            target_service_id TEXT NOT NULL,
            target_endpoint_id TEXT NOT NULL,
            target_session_id TEXT NOT NULL,
            registration_phase TEXT,
            registration_attachment_json TEXT,
            central_session_id TEXT,
            central_secret_sealed BLOB,
            updated_at_ms INTEGER NOT NULL
         )",
    )
    .execute(&mut provider_conn)
    .await
    .expect("create legacy provider table");
    let attachment_json = serde_json::json!({
        "machine_id": machine_id.as_str(),
        "organization_id": org_id,
        "enrollment_id": enrollment_id,
        "workspace_id": workspace_id.as_str(),
    })
    .to_string();
    sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id, target_endpoint_id, target_session_id,
            registration_phase, registration_attachment_json,
            central_session_id, central_secret_sealed, updated_at_ms
         ) VALUES (?, 'claude-local', 'legacy-claude-ahead', 'registered', ?, ?, ?, ?)",
    )
    .bind(&service_id)
    .bind(&attachment_json)
    .bind(central_id.as_str())
    .bind(b"legacy-sealed-gen-1".as_slice())
    .bind(NOW_MS)
    .execute(&mut provider_conn)
    .await
    .expect("seed legacy provider row");
    provider_conn
        .close()
        .await
        .expect("close legacy provider db");

    // Initial rescue copies both rows into credentials.sqlite.
    assert!(
        rescue_legacy_machine_identity_from_path(&legacy_machine_db)
            .await
            .expect("initial machine rescue")
    );
    assert_eq!(
        rescue_legacy_provider_secrets_from_path(&legacy_provider_db)
            .await
            .expect("initial provider rescue"),
        1
    );

    // Advance credentials.sqlite ahead of both legacy files (e.g. `codex-router enroll` + recovery rotation).
    let mut store = CredentialsStore::open(&credentials_db)
        .await
        .expect("open credentials store");
    let mut newer_sealed = vec![1u8];
    newer_sealed.extend_from_slice(&[0xCD; 32]);
    let write_outcome = store
        .write_enrollment_row(&machine_id, 0, NOW_MS + 500, |_| {
            EnrollmentRowChange::<()>::Write(StoredEnrollmentRow::Active {
                generation: 1,
                organization_id: org_id.clone(),
                deployment: "https://switchboard.example".into(),
                enrollment_id: enrollment_id.clone(),
                sealed: newer_sealed.clone(),
                owner_person_id: None,
            })
        })
        .await
        .expect("advance enrollment");
    assert_eq!(write_outcome, EnrollmentRowWrite::Applied);

    let rotated_write = SessionCredentialWrite::new(
        central_id.clone(),
        machine_id.clone(),
        org_id.clone(),
        enrollment_id.clone(),
        workspace_id,
        StoredCredentialHarness::Claude,
        service_id,
        "claude-local".to_owned(),
        SessionId::try_from("legacy-claude-ahead".to_owned()).expect("session id"),
        b"rotated-sealed-gen-2".to_vec(),
    )
    .expect("rotated credential write");
    let rotated = store
        .replace_unconfirmed_recovery_credential(&rotated_write, NOW_MS + 600)
        .await
        .expect("rotate session credential");
    assert_eq!(rotated.secret_generation, 2);
    store.close().await.expect("close credentials store");

    // Re-running legacy rescue (e.g. when MachineLocalStore::open / ProviderOperationStore::open runs later)
    // must accept that credentials.sqlite is already authoritatively ahead.
    assert!(
        !rescue_legacy_machine_identity_from_path(&legacy_machine_db)
            .await
            .expect("machine rescue succeeds when credentials.sqlite is ahead")
    );
    assert_eq!(
        rescue_legacy_provider_secrets_from_path(&legacy_provider_db)
            .await
            .expect("provider rescue succeeds when credentials.sqlite is ahead"),
        0
    );

    // Verify credentials.sqlite retained the newer enrollment generation and rotated secret.
    let mut store = CredentialsStore::open(&credentials_db)
        .await
        .expect("reopen credentials store");
    let current_enrollment = store
        .read_enrollment_row(&machine_id)
        .await
        .expect("read current enrollment");
    assert!(matches!(
        current_enrollment,
        StoredEnrollmentRow::Active { generation: 1, sealed, .. } if sealed == newer_sealed
    ));
    let current_cred = store
        .lookup_session_credential_by_central_id(&central_id)
        .await
        .expect("lookup rotated credential")
        .expect("present");
    assert_eq!(current_cred.secret_generation, 2);
    assert_eq!(current_cred.sealed_secret(), b"rotated-sealed-gen-2");
    store.close().await.expect("close credentials store");
}

mod damaged_rows;
