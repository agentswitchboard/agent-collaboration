use crate::{
    CREDENTIALS_DATABASE, CredentialsStore, SessionCredentialStoreError, SessionCredentialWrite,
    StoredCredentialHarness, StoredCredentialState, StoredRexPane,
};
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use uuid::Uuid;

/// The last migration that the released 0.1.257 brought.
const RELEASED: i64 = 20_261_225_000_001;

pub(super) fn chat(number: u8) -> SessionCredentialWrite {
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
pub(super) fn pane(number: u8, binding: u8, bound_at_ms: i64) -> StoredRexPane {
    let chat = chat(number);
    StoredRexPane {
        binding_id: Uuid::parse_str(&format!("019abcde-f001-7a23-8b46-6789abcdef{binding:02x}"))
            .unwrap(),
        session: workspace_ids::SessionRef {
            machine_id: chat.machine_id().clone(),
            session_id: chat.agent_session_id().clone(),
        },
        agent_program: StoredCredentialHarness::Claude,
        rex_server: "unix:///tmp/work/a%20folder/server.sock".into(),
        rex_block_id: format!("block:019f0000-0000-7000-8000-0000000000{number:02x}"),
        rex_session_id: "session:019f0000-0000-7000-8000-000000000101".into(),
        rex_instance_id: Uuid::parse_str("019f0000-0000-4000-8000-000000000102").unwrap(),
        program_pid: 4_242,
        program_started_at_ms: 1_800_000_000_000,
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
    sqlx::query(
        "INSERT INTO machine_identity
            (machine_id, enrollment_generation, enrollment_json, enrollment_sealed,
             created_at, updated_at)
         VALUES (?, 7, '{}', x'0102', 10, 20)",
    )
    .bind(chat(1).machine_id().as_str())
    .execute(&mut released)
    .await
    .unwrap();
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
    let machine: (String, i64, String, Vec<u8>, i64, i64) = sqlx::query_as(
        "SELECT machine_id, enrollment_generation, enrollment_json, enrollment_sealed,
             created_at, updated_at FROM machine_identity",
    )
    .fetch_one(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    let id = chat(1).machine_id().as_str().to_owned();
    assert_eq!(machine, (id, 7, "{}".into(), vec![1, 2], 10, 20));
    assert!(store.rex_panes().await.unwrap().panes.is_empty());
    store.save_rex_pane(&pane(1, 1, 100)).await.unwrap();
    for number in [2, 3] {
        assert!(matches!(
            store.save_rex_pane(&pane(number, number, 100)).await,
            Err(SessionCredentialStoreError::NotFound)
        ));
    }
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
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert_eq!(store.rex_panes().await.unwrap().panes, [pane(1, 9, 200)]);
    let removed = store.remove_rex_pane(pane(1, 9, 200).binding_id).await;
    assert!(removed.unwrap());
    assert!(store.rex_panes().await.unwrap().panes.is_empty());
}

#[tokio::test]
async fn one_chat_for_each_pane_and_none_for_a_chat_that_is_not_open() {
    let root = tempfile::tempdir().unwrap();
    let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    for number in [1, 2] {
        store
            .save_session_credential(&chat(number), 10)
            .await
            .unwrap();
    }
    store.save_rex_pane(&pane(1, 1, 100)).await.unwrap();
    let mut same_pane = pane(2, 2, 200);
    same_pane.rex_block_id = pane(1, 1, 100).rex_block_id;
    store.save_rex_pane(&same_pane).await.unwrap();
    assert_eq!(store.rex_panes().await.unwrap().panes, [same_pane.clone()]);
    // A chat that cannot be saved takes nobody's place.
    let mut unknown = pane(3, 3, 300);
    unknown.rex_block_id = same_pane.rex_block_id.clone();
    assert!(store.save_rex_pane(&unknown).await.is_err());
    assert_eq!(store.rex_panes().await.unwrap().panes, [same_pane.clone()]);

    let mut generation_change = async |state, at| {
        let changed = store
            .set_session_desired_state(chat(2).central_session_id(), 1, state, at)
            .await;
        assert!(changed.unwrap());
        let saved = store.is_rex_pane_saved(same_pane.binding_id).await.unwrap();
        (saved, store.save_rex_pane(&same_pane).await.is_ok())
    };
    let closed = StoredCredentialState::Closed { closed_at_ms: 20 };
    assert_eq!(generation_change(closed, 20).await, (false, false));
    let open = StoredCredentialState::Open;
    assert_eq!(generation_change(open, 30).await, (false, true));
    let archived = StoredCredentialState::Archived;
    assert_eq!(generation_change(archived, 40).await, (false, false));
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
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let saved = store.rex_panes().await.unwrap();
        assert_eq!(saved.panes, [pane(2, 2, 100)], "{damage}");
        assert_eq!(saved.unreadable, 1, "{damage}");
    }
}
