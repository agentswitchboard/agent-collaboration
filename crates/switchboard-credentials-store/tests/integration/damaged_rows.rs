use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};

async fn released_database(
    path: &std::path::Path,
) -> Result<SqliteConnection, Box<dyn std::error::Error>> {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .pragma("auto_vacuum", "INCREMENTAL"),
    )
    .await?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let shipped = Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version <= 20261227000001)
            .cloned()
            .collect(),
    );
    shipped.run(&mut db).await?;
    Ok(db)
}

fn id(n: u32) -> String {
    format!("019abcde-f001-7a23-8b45-{n:012}")
}

use switchboard_credentials_store::{CREDENTIALS_DATABASE, CredentialsStore, MachineIdentityError};

#[tokio::test]
async fn damaged_credentials_and_panes_do_not_hide_healthy_neighbors() {
    let root = super::private_dir();
    let path = root.path().join(CREDENTIALS_DATABASE);
    let mut db = released_database(&path).await.unwrap();
    for n in 1..=4 {
        sqlx::query("INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,workspace_id,agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,created_at,updated_at,desired_state,closed_at_ms)
            VALUES(?,?,?,?,?,'claude',?,'claude-local',?,x'010203',1,2,'closed',2)")
            .bind(id(n))
            .bind(id(10))
            .bind(id(11))
            .bind(id(12))
            .bind(id(13))
            .bind(id(14))
            .bind(format!("chat-{n}"))
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO rex_pane_bindings(binding_id,agent_session_id,machine_id,agent_program,rex_server,rex_block_id,rex_session_id,rex_instance_id,program_pid,program_started_at_ms,program_name,created_at,updated_at)
            VALUES(?,?,?,'claude','server',?,'session',?,12,1,'program',1,2)")
            .bind(id(n))
            .bind(format!("chat-{n}"))
            .bind(id(10))
            .bind(format!("block-{n}"))
            .bind(id(15))
            .execute(&mut db)
            .await
            .unwrap();
    }
    for statement in [
        "UPDATE session_credentials SET endpoint_id=CAST(endpoint_id AS BLOB) WHERE agent_session_id='chat-1'",
        "UPDATE session_credentials SET workspace_id='bad' WHERE agent_session_id='chat-2'",
        "UPDATE session_credentials SET secret_sealed='wrong-class' WHERE agent_session_id='chat-3'",
        "UPDATE rex_pane_bindings SET rex_server=CAST(rex_server AS BLOB) WHERE agent_session_id='chat-1'",
        "UPDATE rex_pane_bindings SET agent_program='bad' WHERE agent_session_id='chat-2'",
        "UPDATE rex_pane_bindings SET program_pid=2.5 WHERE agent_session_id='chat-3'",
    ] {
        assert_eq!(
            sqlx::query(statement)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    db.close().await.unwrap();
    let mut store = CredentialsStore::open(&path).await.unwrap();
    assert!(store.complete_session_credentials().await.is_err());
    let all = store.list_session_credentials().await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].agent_session_id.as_str(), "chat-4");
    assert_eq!(
        store.closed_session_credentials(&id(12)).await.unwrap(),
        all
    );
    for n in 1..=3 {
        assert!(
            store
                .lookup_session_credential_by_central_id(&id(n).parse().unwrap())
                .await
                .is_err()
        );
        assert!(
            store
                .lookup_session_credential_by_agent_session_id(
                    &format!("chat-{n}").parse().unwrap()
                )
                .await
                .is_err()
        );
    }
    let panes = store.rex_panes().await.unwrap();
    assert_eq!(panes.unreadable, 3);
    assert_eq!(panes.panes.len(), 1);
    assert_eq!(panes.panes[0].session.session_id.as_str(), "chat-4");
    store.close().await.unwrap();
}

#[tokio::test]
async fn damaged_machine_id_is_never_replaced() {
    for damage in [
        "CAST(machine_id AS BLOB)",
        "'broken'",
        "CAST(x'ff' AS TEXT)",
    ] {
        let root = super::private_dir();
        let path = root.path().join(CREDENTIALS_DATABASE);
        let mut db = released_database(&path).await.unwrap();
        sqlx::query("INSERT INTO machine_identity(machine_id,created_at,updated_at) VALUES(?,1,1)")
            .bind(id(1))
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE machine_identity SET machine_id={damage}"
        )))
        .execute(&mut db)
        .await
        .unwrap();
        let read = "SELECT typeof(machine_id),hex(machine_id) FROM machine_identity";
        let before: Vec<(String, String)> = sqlx::query_as(read).fetch_all(&mut db).await.unwrap();
        assert_eq!(before.len(), 1);
        let mut store = CredentialsStore::open(&path).await.unwrap();
        assert!(matches!(
            store.load_or_create_machine_id(3).await,
            Err(MachineIdentityError::InvalidStoredId(_))
        ));
        store.close().await.unwrap();
        let after: Vec<(String, String)> = sqlx::query_as(read).fetch_all(&mut db).await.unwrap();
        assert_eq!(before, after);
    }
}
