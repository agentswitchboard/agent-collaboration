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
        [1, 2, 3, 4, 5]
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
