use router_clock::ManualClock;
use std::os::unix::fs::PermissionsExt;

use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, CredentialsStoreError, SessionCredentialStoreError,
    SessionCredentialWrite, StoredCredentialHarness, StoredEnrollmentRow,
    load_or_create_machine_id, read_machine_enrollment_row_in_directory,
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

fn uuid7_string() -> String {
    Uuid::now_v7().to_string()
}

fn machine_id() -> MachineId {
    uuid7_string().parse().expect("machine id")
}

fn workspace_id() -> WorkspaceId {
    uuid7_string().parse().expect("workspace id")
}

fn central_session_id() -> CentralSessionId {
    CentralSessionId::try_from(uuid7_string()).expect("central session id")
}

fn agent_session_id(label: &str) -> SessionId {
    SessionId::try_from(label.to_owned()).expect("session id")
}

#[tokio::test]
async fn credentials_database_enforces_0600_and_tightens_loose_mode() {
    let dir = private_dir();
    let db_path = dir.path().join(CREDENTIALS_DATABASE);

    let store = CredentialsStore::open(&db_path)
        .await
        .expect("open credentials store");
    let mode = std::fs::symlink_metadata(&db_path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "newly created credentials.sqlite must be 0600");
    store.close().await.expect("close");

    std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o644))
        .expect("loosen permissions");
    let reopened = CredentialsStore::open(&db_path)
        .await
        .expect("reopen credentials store");
    let tightened = std::fs::symlink_metadata(&db_path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(tightened, 0o600, "reopening must tighten mode back to 0600");
    reopened.close().await.expect("close");
}

#[tokio::test]
async fn credentials_database_rejects_symlink_path() {
    let dir = private_dir();
    let target = dir.path().join("other.sqlite");
    std::fs::write(&target, b"").expect("target file");
    let link = dir.path().join(CREDENTIALS_DATABASE);
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let error = CredentialsStore::open(&link)
        .await
        .err()
        .expect("symlink must be rejected");
    assert!(matches!(error, CredentialsStoreError::InvalidDatabasePath));
}

#[tokio::test]
async fn universal_session_credentials_cover_all_harnesses_rotation_and_redaction() {
    let dir = private_dir();
    let db_path = dir.path().join(CREDENTIALS_DATABASE);
    let mut store = CredentialsStore::open(&db_path)
        .await
        .expect("open credentials store");

    let machine = machine_id();
    let org = uuid7_string();
    let enrollment = uuid7_string();
    let workspace = workspace_id();
    let service = uuid7_string();

    let mut central_ids = Vec::new();
    for (harness, endpoint, session) in [
        (
            StoredCredentialHarness::Codex,
            "codex-local",
            "codex-sess-1",
        ),
        (
            StoredCredentialHarness::Claude,
            "claude-local",
            "claude-sess-1",
        ),
        (
            StoredCredentialHarness::Cursor,
            "cursor-local",
            "cursor-sess-1",
        ),
        (
            StoredCredentialHarness::Antigravity,
            "antigravity-local",
            "agy-sess-1",
        ),
    ] {
        let central = central_session_id();
        let secret_bytes = format!("sealed-secret-for-{session}").into_bytes();
        let write = SessionCredentialWrite::new(
            central.clone(),
            machine.clone(),
            org.clone(),
            enrollment.clone(),
            workspace.clone(),
            harness,
            service.clone(),
            endpoint.to_owned(),
            agent_session_id(session),
            secret_bytes.clone(),
        )
        .expect("valid write");

        let debug_text = format!("{write:?}");
        assert!(
            !debug_text.contains("sealed-secret-for"),
            "Debug must redact sealed bytes"
        );

        store
            .save_session_credential(&write, NOW_MS)
            .await
            .expect("save credential");
        let by_central = store
            .lookup_session_credential_by_central_id(&central)
            .await
            .expect("lookup by central")
            .expect("present");
        assert_eq!(by_central.agent_program, harness);
        assert_eq!(by_central.sealed_secret(), secret_bytes.as_slice());
        assert_eq!(by_central.secret_generation, 1);

        let by_agent = store
            .lookup_session_credential_by_agent_session_id(&agent_session_id(session))
            .await
            .expect("lookup by agent")
            .expect("present");
        assert_eq!(by_agent.central_session_id, central);

        let reopened = store
            .reopen_session_credential_by_central_id(&central)
            .await
            .expect("reopen")
            .expect("present on reopen");
        assert_eq!(reopened, by_central);
        central_ids.push((central, harness));
    }

    assert_eq!(
        store.list_session_credentials().await.expect("list").len(),
        4
    );

    // Upsert a Central-authorized reattachment onto a replacement machine/enrollment/secret.
    let (agy_central, _) = central_ids.pop().expect("agy central");
    let new_machine = machine_id();
    let new_enrollment = uuid7_string();
    let new_secret = b"rotated-sealed-secret-v2".to_vec();
    let reattach_v2 = SessionCredentialWrite::new(
        agy_central.clone(),
        new_machine.clone(),
        org.clone(),
        new_enrollment.clone(),
        workspace.clone(),
        StoredCredentialHarness::Antigravity,
        service.clone(),
        "antigravity-local".to_owned(),
        agent_session_id("agy-sess-reattached"),
        new_secret.clone(),
    )
    .expect("reattach write")
    .with_attachment_generation(2)
    .expect("attachment generation 2");
    let rotated = store
        .upsert_authorized_session_credential(&reattach_v2, NOW_MS + 5_000)
        .await
        .expect("upsert credential");
    assert_eq!(rotated.machine_id, new_machine);
    assert_eq!(rotated.enrollment_id, new_enrollment);
    assert_eq!(rotated.agent_session_id.as_str(), "agy-sess-reattached");
    assert_eq!(rotated.sealed_secret(), new_secret.as_slice());
    assert_eq!(rotated.attachment_generation, 2);
    assert_eq!(rotated.secret_generation, 2);

    // Delayed/stale reattachment replies (equal or lower attachment_generation) are rejected.
    let stale_equal = store
        .upsert_authorized_session_credential(&reattach_v2, NOW_MS + 5_500)
        .await
        .expect_err("equal attachment generation must be rejected");
    assert!(matches!(
        stale_equal,
        SessionCredentialStoreError::StaleAttachmentGeneration {
            current: 2,
            incoming: 2
        }
    ));
    let stale_older = reattach_v2
        .clone()
        .with_attachment_generation(1)
        .expect("gen 1");
    let stale_err = store
        .upsert_authorized_session_credential(&stale_older, NOW_MS + 5_600)
        .await
        .expect_err("older attachment generation must be rejected");
    assert!(matches!(
        stale_err,
        SessionCredentialStoreError::StaleAttachmentGeneration {
            current: 2,
            incoming: 1
        }
    ));

    // Fresh target host (zero prior local row for that CentralSessionId) inserts cleanly at gen 3.
    let fresh_central = central_session_id();
    let fresh_attach = SessionCredentialWrite::new(
        fresh_central.clone(),
        new_machine.clone(),
        org.clone(),
        new_enrollment.clone(),
        workspace.clone(),
        StoredCredentialHarness::Codex,
        service.clone(),
        "codex-local".to_owned(),
        agent_session_id("codex-reattached-fresh"),
        b"fresh-host-sealed-secret-v3".to_vec(),
    )
    .expect("fresh attach write")
    .with_attachment_generation(3)
    .expect("attachment generation 3");
    let inserted_fresh = store
        .upsert_authorized_session_credential(&fresh_attach, NOW_MS + 5_700)
        .await
        .expect("fresh target upsert must insert");
    assert_eq!(inserted_fresh.central_session_id, fresh_central);
    assert_eq!(inserted_fresh.attachment_generation, 3);
    assert_eq!(inserted_fresh.secret_generation, 1);

    // Collision on agent_session_id is rejected.
    let dup = SessionCredentialWrite::new(
        central_session_id(),
        new_machine,
        org,
        new_enrollment,
        workspace,
        StoredCredentialHarness::Antigravity,
        service,
        "antigravity-local".to_owned(),
        agent_session_id("agy-sess-reattached"),
        b"other-sealed-bytes".to_vec(),
    )
    .expect("write");
    let collision = store
        .save_session_credential(&dup, NOW_MS + 6_000)
        .await
        .expect_err("duplicate agent_session_id must collide");
    assert!(matches!(collision, SessionCredentialStoreError::Collision));

    assert!(
        store
            .delete_session_credential(&agy_central)
            .await
            .expect("delete")
    );
    assert!(
        store
            .lookup_session_credential_by_central_id(&agy_central)
            .await
            .expect("lookup after delete")
            .is_none()
    );
    store.close().await.expect("close");
}

#[tokio::test]
async fn machine_identity_and_enrollment_row_round_trip_in_credentials_sqlite() {
    let dir = private_dir();
    let id_first = load_or_create_machine_id(dir.path(), NOW_MS)
        .await
        .expect("mint machine id");
    let id_second = load_or_create_machine_id(dir.path(), NOW_MS + 10)
        .await
        .expect("reload machine id");
    assert_eq!(id_first, id_second);

    let mut store = CredentialsStore::open_in_directory(dir.path())
        .await
        .expect("open store");
    assert_eq!(
        store
            .read_enrollment_row(&id_first)
            .await
            .expect("empty row"),
        StoredEnrollmentRow::Empty
    );
    store.close().await.expect("close");

    let status = read_machine_enrollment_row_in_directory(dir.path())
        .await
        .expect("status read");
    assert!(matches!(
        status,
        crate::MachineEnrollmentMetadataRow::Found { machine_id, .. } if machine_id == id_first
    ));
}

#[test]
fn stored_enrollment_row_debug_redacts_sealed_secret() {
    let secret = b"TOP-SECRET-ENROLLMENT-CIPHERTEXT".to_vec();
    let row = StoredEnrollmentRow::Active {
        generation: 3,
        organization_id: uuid7_string(),
        deployment: "https://switchboard.example".to_owned(),
        enrollment_id: uuid7_string(),
        sealed: secret,
        owner_person_id: None,
    };
    let rendered = format!("{row:?}");
    assert!(
        !rendered.contains("TOP-SECRET-ENROLLMENT-CIPHERTEXT"),
        "StoredEnrollmentRow Debug must redact sealed bytes"
    );
    assert!(
        rendered.contains("<redacted 32 bytes>"),
        "StoredEnrollmentRow Debug should show redacted byte count: {rendered}"
    );
}

#[tokio::test]
async fn open_with_injected_clock_and_crash_recovery_credential_rotation() {
    let dir = private_dir();
    let clock =
        ManualClock::new(chrono::DateTime::from_timestamp_millis(NOW_MS).expect("valid timestamp"));
    let mut store = CredentialsStore::open_in_directory_with_clock(dir.path(), &clock)
        .await
        .expect("open credentials store with ManualClock");

    let central = central_session_id();
    let machine = machine_id();
    let org = uuid7_string();
    let enrollment = uuid7_string();
    let workspace = workspace_id();
    let service = uuid7_string();

    let v1 = SessionCredentialWrite::new(
        central.clone(),
        machine.clone(),
        org.clone(),
        enrollment.clone(),
        workspace.clone(),
        StoredCredentialHarness::Claude,
        service.clone(),
        "claude-local".to_owned(),
        agent_session_id("claude-recovery-1"),
        b"sealed-secret-v1".to_vec(),
    )
    .expect("v1 write");

    // First recovery write inserts with secret_generation = 1.
    let saved_v1 = store
        .replace_unconfirmed_recovery_credential(&v1, NOW_MS)
        .await
        .expect("initial recovery insert");
    assert_eq!(saved_v1.secret_generation, 1);
    assert_eq!(saved_v1.sealed_secret(), b"sealed-secret-v1");

    // Crash-window retry for exact same attachment replaces secret and bumps secret_generation.
    let v2 = SessionCredentialWrite::new(
        central.clone(),
        machine.clone(),
        org.clone(),
        enrollment.clone(),
        workspace.clone(),
        StoredCredentialHarness::Claude,
        service.clone(),
        "claude-local".to_owned(),
        agent_session_id("claude-recovery-1"),
        b"sealed-secret-v2".to_vec(),
    )
    .expect("v2 write");
    let saved_v2 = store
        .replace_unconfirmed_recovery_credential(&v2, NOW_MS + 100)
        .await
        .expect("crash-recovery rotation");
    assert_eq!(saved_v2.secret_generation, 2);
    assert_eq!(saved_v2.sealed_secret(), b"sealed-secret-v2");

    // Different attachment identity for the same central_session_id must be rejected.
    let mismatched = SessionCredentialWrite::new(
        central,
        machine,
        org,
        enrollment,
        workspace,
        StoredCredentialHarness::Claude,
        service,
        "claude-local".to_owned(),
        agent_session_id("claude-other-session"),
        b"sealed-secret-v3".to_vec(),
    )
    .expect("mismatched write");
    let err = store
        .replace_unconfirmed_recovery_credential(&mismatched, NOW_MS + 200)
        .await
        .expect_err("mismatched attachment must collide");
    assert!(matches!(err, SessionCredentialStoreError::Collision));
    store.close().await.expect("close");
}

impl CredentialsStore {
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

#[tokio::test]
async fn full_disk_credential_save_recovers_without_reopening_the_store() {
    let root = private_dir();
    let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    let central = central_session_id();
    let write = SessionCredentialWrite::new(
        central.clone(),
        machine_id(),
        uuid7_string(),
        uuid7_string(),
        workspace_id(),
        StoredCredentialHarness::Codex,
        uuid7_string(),
        "codex-local".to_owned(),
        agent_session_id("session"),
        vec![7; 32],
    )
    .unwrap();
    store.force_full_on("INSERT ON session_credentials").await;
    assert!(
        matches!(store.save_session_credential(&write,NOW_MS).await, Err(SessionCredentialStoreError::Database(sqlx::Error::Database(error))) if error.code().as_deref() == Some("13"))
    );
    store.release_full_disk().await;
    assert!(
        store
            .lookup_session_credential_by_central_id(&central)
            .await
            .unwrap()
            .is_none()
    );
    store.save_session_credential(&write, NOW_MS).await.unwrap();
    assert_eq!(
        store
            .lookup_session_credential_by_central_id(&central)
            .await
            .unwrap()
            .unwrap()
            .sealed_secret(),
        &[7; 32]
    );
}

#[tokio::test]
async fn reconnect_refuses_a_replaced_credentials_file() {
    use sqlx::Connection as _;
    let root = private_dir();
    let path = root.path().join(CREDENTIALS_DATABASE);
    let mut store = CredentialsStore::open(&path).await.unwrap();
    store.connection.take().unwrap().close().await.unwrap();
    std::fs::rename(&path, root.path().join("original")).unwrap();
    CredentialsStore::open(&path)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    assert!(matches!(
        store.connection_mut().await,
        Err(sqlx::Error::Protocol(_))
    ));
    assert!(store.connection.is_none());
}
