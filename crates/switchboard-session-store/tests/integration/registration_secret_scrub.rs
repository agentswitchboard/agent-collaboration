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

    // Create a pre-drop WAL database from the shipped migrations before the secret column was removed.
    let mut legacy = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|migration| migration.version < 202612040001)
            .cloned()
            .collect(),
    )
    .run(&mut legacy)
    .await?;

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
