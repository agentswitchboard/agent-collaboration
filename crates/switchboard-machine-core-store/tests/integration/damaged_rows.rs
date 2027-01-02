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
    let shipped = Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version <= 20261228000001)
            .cloned()
            .collect(),
    );
    shipped.run(&mut db).await?;
    Ok(db)
}

fn id(n: u32) -> String {
    format!("019abcde-f001-7a23-8b45-{n:012}")
}

use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use switchboard_credentials_store::{CREDENTIALS_DATABASE, CredentialsStore};
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, MacOutbox, MachineLocalStore, ScheduleAttemptStore,
};
use workspace_model::{
    Caller,
    s4b_schedule_wire::{ScheduleRunOutcome, StartAttempt},
};

#[tokio::test]
async fn damaged_schedule_context_and_histories_do_not_block_recovery() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut db = released_database(&path).await.unwrap();
    let stamp = "2030-01-01T12:00:00.000000000Z";
    let history = serde_json::to_string(&[ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: stamp.parse().unwrap(),
    }])
    .unwrap();
    for n in 1..=6 {
        sqlx::query("INSERT INTO schedule_run_attempts(run_id,attempt,outcomes_json,acknowledged_count,pending_delivery,created_at,updated_at,session_id,endpoint_id,turn_id,deadline_at_ms,recovery_pending)
            VALUES(?,?,?,0,1,?4,?4,'session','codex-local','turn',1900000000000,1)")
            .bind(id(n))
            .bind(i64::from(StartAttempt::AT_MARK.get()))
            .bind(&history)
            .bind(stamp)
            .execute(&mut db)
            .await
            .unwrap();
    }
    for (i, damage) in [
        "session_id=CAST(session_id AS BLOB)",
        "endpoint_id=CAST(endpoint_id AS BLOB)",
        "turn_id=CAST(x'ff' AS TEXT)",
        "deadline_at_ms=2.5",
        "outcomes_json='broken'",
    ]
    .iter()
    .enumerate()
    {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE schedule_run_attempts SET {damage} WHERE run_id=?"
        )))
        .bind(id(u32::try_from(i + 1).unwrap()))
        .execute(&mut db)
        .await
        .unwrap();
    }
    db.close().await.unwrap();
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    let rows = store.accepted_without_terminal().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run_id.as_str(), id(6));
    assert_eq!(rows[0].turn_id.as_deref(), Some("turn"));
    store.close().await.unwrap();
}

#[tokio::test]
async fn damaged_outbox_and_credential_rows_are_redacted_at_trace() {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut db = released_database(&path).await.unwrap();
    let caller: Caller = serde_json::from_value(
        json!({"kind":"session","value":{"machineId":id(9),"sessionId":"sender"}}),
    )
    .unwrap();
    let payload_canary = "payload-do-not-log-89sc";
    let secret_canary = "sealed-do-not-log-23hf";
    for n in 1..=3 {
        let profile = json!({"requestId":id(n),"target":{"kind":"session","to":{"machineId":id(11),"sessionId":"destination"}},"contentDigest":"fixture"});
        let answer = json!({"kind":"sendMessage","messageId":id(22)});
        sqlx::query("INSERT INTO outbox_items(request_id,caller_json,payload_json,item_state,flush_at_ms,expires_at_ms,outcome_json,created_at,updated_at) VALUES(?,?,?,'answered',10,900001,?,1,?)")
            .bind(id(n))
            .bind(serde_json::to_string(&caller).unwrap())
            .bind(profile.to_string())
            .bind(answer.to_string())
            .bind(n)
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE outbox_items SET payload_json=? WHERE request_id=?")
        .bind(payload_canary)
        .bind(id(3))
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE outbox_items SET payload_json=CAST(payload_json AS BLOB) WHERE request_id=?",
    )
    .bind(id(2))
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    let mut store = MachineLocalStore::open(&path).await.unwrap();
    let mut creds = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.path().join(CREDENTIALS_DATABASE)),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,workspace_id,agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,created_at,updated_at)
            VALUES(?,?,?,?,?,'bad',?,'claude-local','bad',?,1,2)")
            .bind(id(1))
            .bind(id(2))
            .bind(id(3))
            .bind(id(4))
            .bind(id(5))
            .bind(id(6))
            .bind(secret_canary.as_bytes())
            .execute(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();

    let capture = tempfile::tempfile().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(capture.try_clone().unwrap())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    tracing::trace!("capture-active");
    let mut outbox = MacOutbox::new(&mut store);
    let pending = outbox.pending_for(&caller).await.unwrap();
    let outgoing = outbox.outgoing_for(&caller, 1).await.unwrap();
    assert!(creds.list_session_credentials().await.unwrap().is_empty());
    drop(guard);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].request_id.as_str(), id(1));
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].request_id.as_str(), id(1));
    let mut capture = capture;
    use std::io::{Read, Seek};
    capture.rewind().unwrap();
    let mut logs = String::new();
    capture.read_to_string(&mut logs).unwrap();
    assert!(logs.contains("capture-active"));
    for table in ["outbox_items", "session_credentials"] {
        assert!(logs.lines().any(|line| line.contains("WARN")
            && line.contains(table)
            && line.contains("unreadable")));
    }
    assert_eq!(logs.matches(payload_canary).count(), 0);
    assert_eq!(logs.matches(secret_canary).count(), 0);
}

#[tokio::test]
async fn filled_admissions_and_defaults_survive_index_upgrade() {
    use switchboard_machine_core_store::{
        pending_session_admission_store::PendingSessionAdmissionStore,
        workspace_default_store::WorkspaceDefaultStore,
    };
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut db = released_database(&path).await.unwrap();
    let stamp = "2030-01-01T00:00:00.000000000Z";
    for n in 1..=3 {
        sqlx::query("INSERT INTO pending_session_admissions(
            pending_admission_id,approval_id,agent_session_id,endpoint_service_id,endpoint_id,
            harness,workspace_id,machine_id,enrollment_id,organization_id,expires_at,created_at,updated_at)
            VALUES(?,?,?,'service','codex-local','codex',?,?,?,?,?8,?8,?8)")
            .bind(id(n))
            .bind(id(n+10))
            .bind(format!("chat-{n}"))
            .bind(id(21))
            .bind(id(22))
            .bind(id(23))
            .bind(id(24))
            .bind(stamp)
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO workspace_defaults(default_id,folder_path,workspace_id,created_at,updated_at)
            VALUES(?,?,?,?4,?4)")
            .bind(id(n))
            .bind(format!("/folder/{n}"))
            .bind(id(21))
            .bind(stamp)
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::query(
        "UPDATE pending_session_admissions SET expires_at='bad' WHERE agent_session_id='chat-2'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("UPDATE workspace_defaults SET workspace_id=CAST(workspace_id AS BLOB) WHERE folder_path='/folder/2'")
        .execute(&mut db)
            .await
            .unwrap();
    db.close().await.unwrap();
    let mut pending = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let rows = pending.list().await.unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r.agent_session_id.as_str())
            .collect::<Vec<_>>(),
        ["chat-1", "chat-3"]
    );
    assert_eq!(
        pending.prune_expired(stamp.parse().unwrap()).await.unwrap(),
        2
    );
    pending.close().await.unwrap();
    let mut defaults = WorkspaceDefaultStore::open(&path).await.unwrap();
    let read = defaults.read().await.unwrap();
    assert_eq!(
        read.folders
            .iter()
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>(),
        ["/folder/1", "/folder/3"]
    );
    assert!(defaults.read_complete().await.is_err());
    defaults.close().await.unwrap();
}
