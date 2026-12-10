use std::fs;

use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, EnrollmentRowChange, EnrollmentRowWrite,
    StoredEnrollmentRow, StoredEnrollmentRowMetadata,
};

use super::{
    MachineEnrollmentMetadataRow, existing_database_read_options, read_enrollment_snapshot,
};

#[tokio::test]
async fn enrollment_snapshot_sees_a_commit_after_read_setup_and_before_sqlite_open() {
    let directory = tempfile::tempdir().expect("fixture root");
    let database = directory.path().join(CREDENTIALS_DATABASE);
    let now_ms = 1_790_000_000_000;
    let mut writer = CredentialsStore::open(&database)
        .await
        .expect("fixture writer");
    let machine_id = writer
        .load_or_create_machine_id(now_ms)
        .await
        .expect("fixture identity");
    writer.close().await.expect("checkpoint fixture database");

    let (options, expected_identity) = existing_database_read_options(&database)
        .expect("reader setup")
        .expect("database exists");
    let wal = directory.path().join(format!("{CREDENTIALS_DATABASE}-wal"));
    assert!(fs::metadata(&wal).map_or_else(
        |error| error.kind() == std::io::ErrorKind::NotFound,
        |metadata| metadata.len() == 0
    ));
    let checkpointed = fs::read(&database).expect("checkpointed database");
    let mut writer = CredentialsStore::open(&database)
        .await
        .expect("reopen fixture writer");
    let organization_id = "019a0000-0000-7000-8000-000000000001";
    let applied = writer
        .write_enrollment_row(&machine_id, 0, now_ms, |_| {
            let mut sealed = vec![1];
            sealed.resize(30, 0);
            EnrollmentRowChange::<()>::Write(StoredEnrollmentRow::Active {
                generation: 1,
                organization_id: organization_id.into(),
                deployment: "https://signin.example/".into(),
                enrollment_id: "019a0000-0000-7000-8000-000000000002".into(),
                sealed,
                owner_person_id: None,
            })
        })
        .await
        .expect("commit after reader setup");
    assert_eq!(applied, EnrollmentRowWrite::Applied);
    assert!(fs::metadata(&wal).expect("live WAL").len() > 0);
    assert_eq!(
        fs::read(&database).expect("credentials database"),
        checkpointed
    );

    let snapshot = read_enrollment_snapshot(&database, &options, expected_identity)
        .await
        .expect("read one SQLite snapshot");
    assert!(
        matches!(
            snapshot,
            MachineEnrollmentMetadataRow::Found {
                machine_id: observed,
                enrollment: StoredEnrollmentRowMetadata::Active { generation: 1, organization_id: organization, .. },
            } if observed == machine_id && organization == organization_id
        ),
        "status snapshot missed the commit after read setup"
    );
    writer.close().await.expect("close fixture writer");
}

#[tokio::test]
async fn pre_upgrade_fallback_handles_three_column_legacy_schema_and_empty_credentials_store() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("fixture root");
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
        .expect("private dir permissions");
    let legacy_db = directory.path().join("machine_local.sqlite");
    let expected_machine_id = "019a0000-0000-7000-8000-000000000077";

    // Seed a 3-column pre-enrollment legacy machine_identity table.
    let mut legacy_conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&legacy_db)
            .create_if_missing(true),
    )
    .await
    .expect("create legacy machine_local.sqlite");
    sqlx::query(
        "CREATE TABLE machine_identity (
            machine_id TEXT PRIMARY KEY NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         )",
    )
    .execute(&mut legacy_conn)
    .await
    .expect("create 3-column machine_identity");
    sqlx::query(
        "INSERT INTO machine_identity (machine_id, created_at, updated_at) VALUES (?, ?, ?)",
    )
    .bind(expected_machine_id)
    .bind(1_790_000_000_000i64)
    .bind(1_790_000_000_000i64)
    .execute(&mut legacy_conn)
    .await
    .expect("seed 3-column machine_identity");
    legacy_conn.close().await.expect("close legacy db");

    // Case 1: credentials.sqlite does not exist (DatabaseAbsent) -> falls back to 3-column legacy schema.
    let before_credentials = super::read_machine_enrollment_row_in_directory(directory.path())
        .await
        .expect("fallback read before credentials.sqlite exists");
    assert!(matches!(
        before_credentials,
        MachineEnrollmentMetadataRow::Found {
            machine_id,
            enrollment: StoredEnrollmentRowMetadata::Empty,
        } if machine_id.as_str() == expected_machine_id
    ));

    // Case 2: credentials.sqlite exists without a machine_identity row (MachineAbsent, e.g. created by
    // ProviderOperationStore::open before MachineLocalStore::open) -> still falls back to legacy machine_local.sqlite.
    let credentials_path = directory.path().join(CREDENTIALS_DATABASE);
    let empty_creds = CredentialsStore::open(&credentials_path)
        .await
        .expect("create empty credentials.sqlite");
    empty_creds.close().await.expect("close empty credentials");

    let after_empty_credentials = super::read_machine_enrollment_row_in_directory(directory.path())
        .await
        .expect("fallback read when credentials.sqlite has no machine_identity row");
    assert!(matches!(
        after_empty_credentials,
        MachineEnrollmentMetadataRow::Found {
            machine_id,
            enrollment: StoredEnrollmentRowMetadata::Empty,
        } if machine_id.as_str() == expected_machine_id
    ));
}
