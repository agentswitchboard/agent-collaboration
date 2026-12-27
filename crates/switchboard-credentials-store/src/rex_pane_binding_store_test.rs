use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, SessionCredentialStoreError, SessionCredentialWrite,
    StoredCredentialHarness, StoredCredentialState, StoredRexPane,
};
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use uuid::Uuid;

/// The last migration that the released 0.1.257 brought.
const RELEASED: i64 = 20_261_225_000_001;

fn chat(number: u8) -> SessionCredentialWrite {
    SessionCredentialWrite::new(
        format!("019abcde-f001-7a23-8b45-6789abcdef{number:02x}")
            .parse()
            .unwrap(),
        "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
        "019abcde-f001-7a23-8b45-6789abcdef22".into(),
        "019abcde-f001-7a23-8b45-6789abcdef23".into(),
        "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
        StoredCredentialHarness::Claude,
        "019abcde-f001-7a23-8b45-6789abcdef20".into(),
        "claude-local".into(),
        format!("chat-{number}").parse().unwrap(),
        vec![1, 2, 3],
    )
    .unwrap()
}
fn pane(number: u8, binding: u8, bound_at_ms: i64) -> StoredRexPane {
    let chat = chat(number);
    StoredRexPane {
        binding_id: Uuid::parse_str(&format!("019abcde-f001-7a23-8b46-6789abcdef{binding:02x}"))
            .unwrap(),
        session: workspace_ids::SessionRef {
            machine_id: chat.machine_id().clone(),
            session_id: chat.agent_session_id().clone(),
        },
        agent_program: StoredCredentialHarness::Claude,
        rex_server: "unix:///Users/tester/Library/Application%20Support/rex/server.sock".into(),
        rex_block_id: "block:01a2b873-33ac-7122-9737-39f67023b18a".into(),
        rex_session_id: "session:01a2b873-33ab-7a93-b0de-6888ef70508d".into(),
        rex_instance_id: Uuid::parse_str("eab43686-ae38-4ff7-8d2b-4e761c024b57").unwrap(),
        program_pid: 50_221,
        program_started_at_ms: 1_798_391_000_000,
        program_name: "2.1.358".into(),
        bound_at_ms,
    }
}

#[tokio::test]
async fn a_store_filled_by_the_last_release_keeps_its_chats_and_takes_panes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(CREDENTIALS_DATABASE);
    let shipped = Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|migration| migration.version <= RELEASED)
            .cloned()
            .collect(),
    );
    assert_eq!(shipped.iter().count(), 2);
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut released = SqliteConnection::connect_with(&options).await.unwrap();
    shipped.run(&mut released).await.unwrap();
    for (number, state, closed_at) in [
        (1_u8, "open", None),
        (2, "closed", Some(5_i64)),
        (3, "archived", None),
    ] {
        let chat = chat(number);
        sqlx::query(
            "INSERT INTO session_credentials (central_session_id, machine_id, organization_id,
                enrollment_id, workspace_id, agent_program, endpoint_service_id, endpoint_id,
                agent_session_id, secret_sealed, attachment_generation, secret_generation,
                created_at, updated_at, desired_state, closed_at_ms)
             VALUES (?, ?, ?, ?, ?, 'claude', ?, ?, ?, ?, 2, 3, 10, 20, ?, ?)",
        )
        .bind(chat.central_session_id().as_str())
        .bind(chat.machine_id().as_str())
        .bind(chat.organization_id())
        .bind(chat.enrollment_id())
        .bind(chat.workspace_id().as_str())
        .bind(chat.endpoint_service_id())
        .bind(chat.endpoint_id())
        .bind(chat.agent_session_id().as_str())
        .bind(chat.sealed_secret())
        .bind(state)
        .bind(closed_at)
        .execute(&mut released)
        .await
        .unwrap();
    }
    released.close().await.unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();

    let mut store = CredentialsStore::open(&path).await.unwrap();
    for (number, state) in [
        (1, StoredCredentialState::Open),
        (2, StoredCredentialState::Closed { closed_at_ms: 5 }),
        (3, StoredCredentialState::Archived),
    ] {
        let kept = store
            .lookup_session_credential_by_agent_session_id(chat(number).agent_session_id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.desired_state, state);
        assert_eq!(kept.sealed_secret(), [1, 2, 3]);
        assert_eq!(
            (
                kept.attachment_generation,
                kept.secret_generation,
                kept.created_at
            ),
            (2, 3, 10)
        );
    }
    assert!(store.rex_panes().await.unwrap().panes.is_empty());
    store.save_rex_pane(&pane(1, 1, 100)).await.unwrap();
    store.close().await.unwrap();
    let mut store = CredentialsStore::open(&path).await.unwrap();
    assert_eq!(store.rex_panes().await.unwrap().panes, [pane(1, 1, 100)]);
}

#[tokio::test]
async fn one_pane_for_each_chat_follows_the_newest_binding_and_the_chat() {
    let root = tempfile::tempdir().unwrap();
    let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    assert!(matches!(
        store.save_rex_pane(&pane(1, 1, 100)).await,
        Err(SessionCredentialStoreError::NotFound)
    ));
    for number in [1, 2] {
        store
            .save_session_credential(&chat(number), 10)
            .await
            .unwrap();
        store
            .save_rex_pane(&pane(number, number, 100))
            .await
            .unwrap();
    }
    store.save_rex_pane(&pane(1, 9, 200)).await.unwrap();
    let removed_old = store.remove_rex_pane(pane(1, 1, 100).binding_id).await;
    assert!(!removed_old.unwrap());
    let saved = store.rex_panes().await.unwrap();
    assert_eq!(saved.panes, [pane(2, 2, 100), pane(1, 9, 200)]);

    // The pane goes with the chat's credential.
    sqlx::query("DELETE FROM session_credentials WHERE agent_session_id = 'chat-2'")
        .execute(&mut store.connection)
        .await
        .unwrap();
    assert_eq!(store.rex_panes().await.unwrap().panes, [pane(1, 9, 200)]);
    let removed = store.remove_rex_pane(pane(1, 9, 200).binding_id).await;
    assert!(removed.unwrap());
    assert!(store.rex_panes().await.unwrap().panes.is_empty());
}

#[tokio::test]
async fn a_damaged_row_is_counted_and_hides_no_other() {
    for damage in [
        "binding_id = 'x'",
        "agent_program = 'other'",
        "rex_server = ''",
        "rex_instance_id = 'x'",
        "program_name = ''",
        "program_pid = 1",
        "program_pid = 99999999999",
        "machine_id = 'x'",
        "updated_at = -1",
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
            .await
            .unwrap();
        for number in [1, 2] {
            store
                .save_session_credential(&chat(number), 10)
                .await
                .unwrap();
            store
                .save_rex_pane(&pane(number, number, 100))
                .await
                .unwrap();
        }
        let statement =
            format!("UPDATE rex_pane_bindings SET {damage} WHERE agent_session_id = 'chat-1'");
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut store.connection)
            .await
            .unwrap();
        let saved = store.rex_panes().await.unwrap();
        assert_eq!(saved.panes, [pane(2, 2, 100)], "{damage}");
        assert_eq!(saved.unreadable, 1, "{damage}");
    }
}
