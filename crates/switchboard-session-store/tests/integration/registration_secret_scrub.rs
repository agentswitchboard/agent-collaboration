use super::{ProviderOperationStore, SERVICE_ID, TestResult};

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
