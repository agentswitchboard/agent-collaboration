//! Check Workspace bot SQL against the Central schema and exercise strict stored-row decoding.
use super::{
    decode_bot_approval_view, decode_bot_internal_session_view, decode_workspace_bot_view,
    list_bot_approval_requests, list_bot_internal_sessions, list_workspace_bots,
    read_bot_internal_session_by_id,
};
use central_engine_test_support::sqlite::database;
use central_storage::{
    BatchOutcome, ReadOutcome, SqlValue, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{CentralStore, DueEntry, DueListQuery};
use sqlx::{Column as _, Row as _, SqliteConnection, ValueRef as _};
use tokio::sync::Mutex;
use workspace_ids::{BotSessionId, WorkspaceBotId, WorkspaceId};
use workspace_model::workspace_bot_wire::WorkspaceBotState;

#[path = "workspace_bot_store_sql_test.rs"]
mod query_checks;

#[test]
fn every_workspace_bot_query_matches_central_schema() {
    query_checks::assert_workspace_bot_queries_match_central_schema();
}

#[test]
fn stored_row_decoders_reject_corrupt_actor_kind_enums_and_non_null_machine_id() {
    let bot_cols: Vec<String> = [
        "bot_id",
        "actor_kind",
        "workspace_id",
        "display_name",
        "harness_kind",
        "bot_state",
        "registered_by_person_id",
        "revoked_by_person_id",
        "revoked_at",
        "created_at",
        "updated_at",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let make_bot_row = |actor_kind: &str, harness: &str, state: &str| {
        vec![
            SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
            SqlValue::Text(actor_kind.into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
            SqlValue::Text("Bot".into()),
            SqlValue::Text(harness.into()),
            SqlValue::Text(state.into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000501".into()),
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
        ]
    };

    for (actor_kind, harness, state) in [
        ("machine_session", "pi_durable", "active"),
        ("switchboard_bot", "pi_durable", "active"),
        ("workspace_bot", "external_webhook", "active"),
        ("workspace_bot", "pi_durable", "paused"),
        ("workspace_bot", "pi_durable", "revoked"),
    ] {
        let row = make_bot_row(actor_kind, harness, state);
        let outcome = ReadOutcome {
            columns: bot_cols.clone(),
            rows: vec![row.clone()],
        };
        assert!(matches!(
            decode_workspace_bot_view(&outcome, &row),
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    let sess_cols: Vec<String> = [
        "bot_session_id",
        "bot_id",
        "workspace_id",
        "session_state",
        "started_at",
        "ended_at",
        "created_at",
        "updated_at",
        "bot_actor_kind",
        "bot_workspace_id",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for (actor_kind, bot_ws, state) in [
        (
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
            "zombie",
        ),
        (
            "switchboard_bot",
            "019f0000-0000-7000-8000-000000000001",
            "active",
        ),
        (
            "agent_session",
            "019f0000-0000-7000-8000-000000000001",
            "active",
        ),
        (
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000002",
            "active",
        ),
    ] {
        let row = vec![
            SqlValue::Text("019f0000-0000-7000-8000-000000000201".into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
            SqlValue::Text(state.into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Null,
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text(actor_kind.into()),
            SqlValue::Text(bot_ws.into()),
        ];
        let sess_outcome = ReadOutcome {
            columns: sess_cols.clone(),
            rows: vec![row.clone()],
        };
        assert!(matches!(
            decode_bot_internal_session_view(&sess_outcome, &row),
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    let appr_cols: Vec<String> = [
        "approval_request_id",
        "bot_id",
        "bot_session_id",
        "origin_kind",
        "workspace_id",
        "machine_id",
        "summary",
        "state",
        "created_at",
        "updated_at",
        "bot_actor_kind",
        "bot_workspace_id",
        "joined_session_id",
        "joined_session_bot_id",
        "joined_session_workspace_id",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for (origin_kind, machine_id, state, actor_kind, bot_ws) in [
        (
            Some("machine_session"),
            SqlValue::Null,
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("switchboard_bot"),
            SqlValue::Null,
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            None,
            SqlValue::Null,
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("future_origin"),
            SqlValue::Null,
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("workspace_bot"),
            SqlValue::Text("019f0000-0000-7000-8000-000000000601".into()),
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("workspace_bot"),
            SqlValue::Null,
            "bogus",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("workspace_bot"),
            SqlValue::Null,
            "waiting",
            "switchboard_bot",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("workspace_bot"),
            SqlValue::Null,
            "waiting",
            "agent_session",
            "019f0000-0000-7000-8000-000000000001",
        ),
        (
            Some("workspace_bot"),
            SqlValue::Null,
            "waiting",
            "workspace_bot",
            "019f0000-0000-7000-8000-000000000002",
        ),
    ] {
        let row = vec![
            SqlValue::Text("019f0000-0000-7000-8000-000000000301".into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
            SqlValue::Null,
            origin_kind.map_or(SqlValue::Null, |kind: &str| SqlValue::Text(kind.into())),
            SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
            machine_id,
            SqlValue::Text("Summary".into()),
            SqlValue::Text(state.into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text(actor_kind.into()),
            SqlValue::Text(bot_ws.into()),
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Null,
        ];
        let outcome = ReadOutcome {
            columns: appr_cols.clone(),
            rows: vec![row.clone()],
        };
        assert!(matches!(
            decode_bot_approval_view(&outcome, &row),
            Err(StoreFailure::Corrupt { .. })
        ));
    }
}

struct SqliteTestCentralStore(Mutex<SqliteConnection>);

impl CentralStore for SqliteTestCentralStore {
    async fn run_batch(&self, _batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let mut conn = self.0.lock().await;
        let mut query = sqlx::query(statement.sql);
        for arg in statement.args {
            query = match arg {
                SqlValue::Null => query.bind(Option::<String>::None),
                SqlValue::Integer(n) => query.bind(i64::from(n)),
                SqlValue::Text(s) => query.bind(s),
                SqlValue::Blob(bytes) => query.bind(bytes),
            };
        }
        let fetched = query
            .fetch_all(&mut *conn)
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let columns = fetched
            .first()
            .map(|row| row.columns().iter().map(|c| c.name().to_owned()).collect())
            .unwrap_or_default();
        let rows: Vec<Vec<SqlValue>> = fetched
            .iter()
            .map(|row| {
                (0..row.columns().len())
                    .map(|idx| {
                        let raw = row
                            .try_get_raw(idx)
                            .map_err(|_| StoreFailure::Unavailable)?;
                        if raw.is_null() {
                            Ok(SqlValue::Null)
                        } else if let Ok(text) = row.try_get::<String, _>(idx) {
                            Ok(SqlValue::Text(text))
                        } else {
                            let int: i64 =
                                row.try_get(idx).map_err(|_| StoreFailure::Unavailable)?;
                            Ok(SqlValue::Integer(
                                int.try_into().map_err(|_| StoreFailure::Unavailable)?,
                            ))
                        }
                    })
                    .collect::<Result<Vec<_>, StoreFailure>>()
            })
            .collect::<Result<Vec<_>, StoreFailure>>()?;
        Ok(ReadOutcome { columns, rows })
    }

    async fn read_timed_due_entries(
        &self,
        _query: DueListQuery,
    ) -> Result<Vec<DueEntry>, StoreFailure> {
        Ok(Vec::new())
    }

    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn published_alarm(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>, StoreFailure> {
        Ok(None)
    }
}

#[tokio::test]
async fn live_sqlite_store_reads_fail_corrupt_on_invalid_filtered_state_and_cross_ownership() {
    let mut conn = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let ts = "2026-12-03T10:00:00.000Z";
    let ws1 = "019f0000-0000-7000-8000-000000000001";
    let ws2 = "019f0000-0000-7000-8000-000000000002";
    let bot1 = "019f0000-0000-7000-8000-000000000101";
    let bot2 = "019f0000-0000-7000-8000-000000000102";
    let sess1 = "019f0000-0000-7000-8000-000000000201";
    let sess2 = "019f0000-0000-7000-8000-000000000202";
    let appr1 = "019f0000-0000-7000-8000-000000000301";
    let person = "019f0000-0000-7000-8000-000000000501";

    for (ws_id, name) in [(ws1, "WS1"), (ws2, "WS2")] {
        sqlx::query(
            "INSERT INTO directory_workspaces (workspace_id, name, description, state, created_at, updated_at) VALUES (?1, ?2, 'desc', 'active', ?3, ?3)",
        )
        .bind(ws_id)
        .bind(name)
        .bind(ts)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    for (bid, ws_id, name, state) in [
        (bot1, ws1, "Bot 1", "active"),
        (bot2, ws1, "Bot 2", "corrupt_state"),
    ] {
        sqlx::query(
            "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?1, 'workspace_bot', 'm15', ?2, ?2)",
        )
        .bind(bid)
        .bind(ts)
        .execute(&mut conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO actor_workspace_bots (bot_id, workspace_id, display_name, harness_kind, bot_state, registered_by_person_id, created_at, updated_at) VALUES (?1, ?2, ?3, 'pi_durable', ?4, ?5, ?6, ?6)",
        )
        .bind(bid)
        .bind(ws_id)
        .bind(name)
        .bind(state)
        .bind(person)
        .bind(ts)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    // 1. Corrupt bot_state MUST NOT be silently skipped by ListBots(state = Some(Active))!
    let store = SqliteTestCentralStore(Mutex::new(conn));
    let ws1_id: WorkspaceId = ws1.parse().unwrap();
    let bot1_id: WorkspaceBotId = bot1.parse().unwrap();
    let sess1_id: BotSessionId = sess1.parse().unwrap();
    assert!(
        matches!(
            list_workspace_bots(
                &store,
                Some(&ws1_id),
                Some(WorkspaceBotState::Active),
                None,
                51,
                |_| true,
            )
            .await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "ListBots(state=Active) must fail Corrupt when a stored row has invalid bot_state"
    );

    // Fix bot2's state to active and move bot2 to ws2 so we can test cross-workspace session & approval corruption.
    {
        let mut conn = store.0.lock().await;
        sqlx::query(
            "UPDATE actor_workspace_bots SET bot_state = 'active', workspace_id = ?1 WHERE bot_id = ?2",
        )
        .bind(ws2)
        .bind(bot2)
        .execute(&mut *conn)
        .await
        .unwrap();
        // 2. Session owned by bot1 (home ws1) but stored with workspace_id = ws2 -> Corrupt!
        sqlx::query(
            "INSERT INTO workspace_bot_internal_sessions (bot_session_id, bot_id, workspace_id, session_state, started_at, ended_at, created_at, updated_at) VALUES (?1, ?2, ?3, 'active', ?4, NULL, ?4, ?4)",
        )
        .bind(sess1)
        .bind(bot1)
        .bind(ws2)
        .bind(ts)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    assert!(
        matches!(
            read_bot_internal_session_by_id(&store, &sess1_id).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "read_bot_internal_session_by_id must reject cross-workspace session row"
    );
    assert!(
        matches!(
            list_bot_internal_sessions(&store, &bot1_id, None, 51).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "list_bot_internal_sessions must reject cross-workspace session row"
    );

    // Fix sess1 workspace to ws1, add sess2 owned by bot2 (ws2), then test approval corruption:
    {
        let mut conn = store.0.lock().await;
        sqlx::query(
            "UPDATE workspace_bot_internal_sessions SET workspace_id = ?1 WHERE bot_session_id = ?2",
        )
        .bind(ws1)
        .bind(sess1)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workspace_bot_internal_sessions (bot_session_id, bot_id, workspace_id, session_state, started_at, ended_at, created_at, updated_at) VALUES (?1, ?2, ?3, 'active', ?4, NULL, ?4, ?4)",
        )
        .bind(sess2)
        .bind(bot2)
        .bind(ws2)
        .bind(ts)
        .execute(&mut *conn)
        .await
        .unwrap();
        // 3a. Approval for bot1 (home ws1) with mismatched workspace_id = ws2 -> Corrupt!
        sqlx::query(
            "INSERT INTO approval_requests (approval_row_id, workspace_id, origin_kind, machine_id, created_at, updated_at) VALUES (?1, ?2, 'workspace_bot', NULL, ?3, ?3)",
        )
        .bind(appr1)
        .bind(ws2)
        .bind(ts)
        .execute(&mut *conn)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workspace_bot_approval_requests (approval_request_id, bot_id, bot_session_id, summary, state) VALUES (?1, ?2, NULL, 'Deploy', 'waiting')",
        )
        .bind(appr1)
        .bind(bot1)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    assert!(
        matches!(
            list_bot_approval_requests(&store, Some(&bot1_id), None, None, 51, None).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "list_bot_approval_requests must reject approval whose workspace_id != owning bot workspace_id"
    );
    assert!(
        matches!(
            list_bot_approval_requests(&store, None, Some(&ws1_id), None, 51, None).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "list_bot_approval_requests filtered by owning bot home workspace must fail corrupt on mismatched approval workspace_id"
    );
    assert!(
        matches!(
            list_bot_approval_requests(&store, Some(&bot1_id), Some(&ws1_id), None, 51, None).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "list_bot_approval_requests filtered by bot and home workspace must fail corrupt on mismatched approval workspace_id"
    );

    // 3b. Approval for bot1 (ws1) pointing at foreign bot2's session sess2 -> Corrupt!
    {
        let mut conn = store.0.lock().await;
        sqlx::query("UPDATE approval_requests SET workspace_id = ?1 WHERE approval_row_id = ?2")
            .bind(ws1)
            .bind(appr1)
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("UPDATE workspace_bot_approval_requests SET bot_session_id = ?1 WHERE approval_request_id = ?2")
            .bind(sess2)
            .bind(appr1)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    assert!(
        matches!(
            list_bot_approval_requests(&store, Some(&bot1_id), None, None, 51, None).await,
            Err(StoreFailure::Corrupt { .. })
        ),
        "list_bot_approval_requests must reject approval pointing to another bot's internal session"
    );

    // 3c. Pointing to bot1's own valid session sess1 succeeds!
    {
        let mut conn = store.0.lock().await;
        sqlx::query(
            "UPDATE workspace_bot_approval_requests SET bot_session_id = ?1 WHERE approval_request_id = ?2",
        )
        .bind(sess1)
        .bind(appr1)
        .execute(&mut *conn)
        .await
        .unwrap();
    }
    let ok = list_bot_approval_requests(&store, Some(&bot1_id), Some(&ws1_id), None, 51, None)
        .await
        .unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].bot_session_id(), Some(&sess1_id));
    // A person sees it only through the bot's own workspace, chosen in the query.
    let ws2_id: WorkspaceId = ws2.parse().unwrap();
    for (visible, expected) in [(ws1_id.clone(), 1), (ws2_id, 0)] {
        let scoped = list_bot_approval_requests(
            &store,
            None,
            None,
            None,
            51,
            Some(&std::collections::BTreeSet::from([visible])),
        )
        .await
        .unwrap();
        assert_eq!(scoped.len(), expected);
    }

    // Simulate an orphaned bot subtype encountered when opening a corrupt store.
    {
        let mut conn = store.0.lock().await;
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("DELETE FROM approval_requests WHERE approval_row_id = ?1")
            .bind(appr1)
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    assert!(matches!(
        list_bot_approval_requests(&store, Some(&bot1_id), Some(&ws1_id), None, 51, None).await,
        Err(StoreFailure::Corrupt { .. })
    ));
}
