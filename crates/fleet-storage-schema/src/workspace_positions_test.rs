use super::super::{before_workspace_positions_migrator, positions_fixture::*, workspace_migrator};
use sqlx::{Connection, Row, SqliteConnection};

async fn before_positions() -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    before_workspace_positions_migrator()
        .run(&mut db)
        .await
        .unwrap();
    db
}

async fn insert_fixture(db: &mut SqliteConnection, (sql, args): SeedStatement) {
    let query = args
        .into_iter()
        .fold(sqlx::query(sql), |query, value| query.bind(value));
    assert_eq!(query.execute(db).await.unwrap().rows_affected(), 1);
}

#[tokio::test]
async fn workspace_positions_backfill_empty_and_populated_all_14_tables() {
    let mut empty = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    workspace_migrator().run(&mut empty).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(VERSIONS)
            .fetch_all(&mut empty)
            .await
            .unwrap(),
        [1, 2, 3, 4, 20261229164400, 20261229164401, 20261230020000]
    );

    let mut db = before_positions().await;
    for row in populated_workspace() {
        insert_fixture(&mut db, row).await;
    }
    workspace_migrator().run(&mut db).await.unwrap();
    for table in TABLES {
        let rows = sqlx::query_as::<_, (String, i64)>(table.read)
            .fetch_all(&mut db)
            .await
            .unwrap();
        assert_eq!(rows, table.expected_positions(), "{}", table.table);
        assert!(rows.iter().all(|(_, position)| *position > 0));
    }
}

#[tokio::test]
async fn filled_workspace_preserves_deliverables_and_log_bodies_across_both_upgrades() {
    let mut db = before_positions().await;
    for row in populated_workspace() {
        insert_fixture(&mut db, row).await;
    }
    for version in [4, 20261229164400, 20261229164401, 20261230020000] {
        sqlx::migrate::Migrator::with_migrations(
            workspace_migrator()
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        )
        .run(&mut db)
        .await
        .unwrap();
        if version >= 20261229164400 {
            let rows = sqlx::query_as::<_,(String,String,String)>(
                "SELECT deliverable_id,title,status FROM workspace_deliverables ORDER BY deliverable_id"
            ).fetch_all(&mut db).await.unwrap();
            assert_eq!(
                rows,
                [
                    (TABLES[3].id(0), "Release".into(), "open".into()),
                    (TABLES[3].id(1), "Release".into(), "open".into()),
                ]
            );
        }
    }
    let log = sqlx::query_as::<_,(String,String,Option<String>,Option<String>)>(
        "SELECT entry_id,body,text_deleted_at,text_deleted_by_person_id FROM workspace_work_log_entries ORDER BY entry_id"
    ).fetch_all(&mut db).await.unwrap();
    assert_eq!(
        log,
        [
            (TABLES[7].id(0), "Notes".into(), None, None),
            (TABLES[7].id(1), "Notes".into(), None, None),
        ]
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_initiative_projects")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn workspace_positions_backfill_update_plans_use_changes_by_item_index() {
    let mut db = before_positions().await;
    let migration =
        include_str!("../migrations/workspace/0003_workspace_read_indexes_and_positions.sql");
    let sql = migration
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut checked = Vec::new();
    for statement in sql.split(';').map(str::trim) {
        if statement.starts_with("ALTER TABLE") {
            sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
                .execute(&mut db)
                .await
                .unwrap();
        } else if let Some(name) = statement
            .strip_prefix("UPDATE ")
            .and_then(|s| s.split_whitespace().next())
            && TABLES
                .iter()
                .any(|t| t.table == name && t.item_kind.is_some())
        {
            let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {statement}"
            )))
            .fetch_all(&mut db)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
            assert!(
                plan.iter().any(|line| line
                    .contains("SEARCH c USING INDEX changes_by_item (item_kind=? AND item_id=?")),
                "{name}: {plan:?}"
            );
            assert!(
                !plan.iter().any(|line| line.contains("SCAN c")),
                "{name}: {plan:?}"
            );
            checked.push(name);
        }
    }
    checked.sort_unstable();
    checked.dedup();
    assert_eq!(checked.len(), 11, "{checked:?}");
}

#[tokio::test]
async fn workspace_positions_backfill_fails_closed_when_creating_change_is_missing() {
    for change in [None, Some((1, "updated")), Some((0, "created"))] {
        let mut db = before_positions().await;
        let area = &TABLES[0];
        insert_fixture(&mut db, area.seed_row(0, 0)).await;
        if let Some((position, event)) = change {
            insert_fixture(&mut db, area.seed_change(0, position, "area", event)).await;
        }
        let error = workspace_migrator().run(&mut db).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("NOT NULL constraint failed: workspace_areas.created_position"),
            "{change:?}: {error}"
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(VERSIONS)
                .fetch_all(&mut db)
                .await
                .unwrap(),
            [1, 2]
        );
        assert!(
            sqlx::query(PARTIAL_COLUMNS)
                .fetch_all(&mut db)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
