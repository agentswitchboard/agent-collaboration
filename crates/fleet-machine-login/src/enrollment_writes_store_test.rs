//! The allowance-limit guard against a migrated SQLite central store, so the
//! guard's own SQL is what is proven to stop a commit at the limit.
use super::*;
use central_storage::RowExpectation;
use fleet_storage_schema::workspace_migrations::central_migrator;
use fleet_store_sqlx::SqliteObjectStore;
use std::path::Path;

const AT: &str = "2030-03-17T17:46:40.000Z";
const MACHINE: &str = "019a3dce-2000-7000-8000-000000000001";

/// A store whose machine holds `active` active pairs and one withdrawn pair.
async fn store_with_active_pairs(active: i64) -> SqliteObjectStore {
    let store = SqliteObjectStore::open_and_migrate(Path::new(":memory:"), &central_migrator())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?1,'Machine','enrolled',1,?2,?2)",
    )
    .bind(MACHINE)
    .bind(AT)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) SELECT printf('019a3dce-2000-7000-8000-%012x', 4096 + i), printf('Workspace %d', i), 'active', ?2, ?2 FROM n",
    )
    .bind(active)
    .bind(AT)
    .execute(store.pool())
    .await
    .unwrap();
    // Workspace `active` is the withdrawn pair; the rest are active.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) SELECT printf('019a3dce-2000-7000-9000-%012x', i), ?2, printf('019a3dce-2000-7000-8000-%012x', 4096 + i), CASE WHEN i = ?1 THEN 'withdrawn' ELSE 'active' END, 'seed:machineAllowanceChanged', 'person', ?3, ?3 FROM n",
    )
    .bind(active)
    .bind(MACHINE)
    .bind(AT)
    .execute(store.pool())
    .await
    .unwrap();
    store
}

/// The rows the limit guard changes for `MACHINE`, as the batch would run it.
async fn guarded_rows(store: &SqliteObjectStore) -> u64 {
    let facts = EnrollmentFacts::checked(
        "019a3dce-2000-7000-8000-00000000000f"
            .to_owned()
            .try_into()
            .unwrap(),
        None,
        None,
        None,
    )
    .unwrap();
    let change = EnrollmentChange::GuardActiveAllowanceLimit {
        machine_id: MACHINE.parse().unwrap(),
        limit: crate::policy::MAX_ACTIVE_ALLOWANCES_PER_MACHINE,
    };
    let [guard] = statements(&facts, &[change], 1_900_000_000_000)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(guard.expect, RowExpectation::Exactly(1));
    let mut query = sqlx::query(guard.statement.sql);
    for argument in guard.statement.args {
        query = match argument {
            SqlValue::Text(value) => query.bind(value),
            SqlValue::Integer(value) => query.bind(value.get()),
            other => panic!("unexpected guard argument {other:?}"),
        };
    }
    query.execute(store.pool()).await.unwrap().rows_affected()
}

#[tokio::test]
async fn the_limit_guard_holds_below_the_limit_and_stops_the_commit_at_it() {
    let limit = i64::try_from(crate::policy::MAX_ACTIVE_ALLOWANCES_PER_MACHINE).unwrap();
    for (active, expected_rows) in [(limit - 1, 1), (limit, 0)] {
        // Arrange: a withdrawn pair beside the active ones does not count.
        let store = store_with_active_pairs(active).await;

        // Act
        let rows = guarded_rows(&store).await;

        // Assert: one row holds the batch; none rolls it back.
        assert_eq!(rows, expected_rows, "{active} active pairs");
    }
}
