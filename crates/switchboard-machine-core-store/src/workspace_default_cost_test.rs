use super::*;
use crate::sqlite_steps::count_sqlite_steps;

#[tokio::test]
async fn folder_inventory_reads_once_per_returned_default() {
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store =
            WorkspaceDefaultStore::open(&root.path().join(crate::MACHINE_LOCAL_DATABASE))
                .await
                .unwrap();
        let db = store.0.connection_mut().await.unwrap();
        sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO workspace_defaults(default_id,folder_path,workspace_id,created_at,updated_at)
            SELECT printf('019abcde-f001-7a23-8b44-%012x',n),printf('/folder/%06d',n),'019abcde-f001-7a23-8b45-6789abcdef24',?2,?2 FROM ids")
            .bind(size)
            .bind("2030-01-01T00:00:00.000000000Z")
            .execute(&mut *db)
            .await
            .unwrap();
        let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {READ_DEFAULTS}"
        )))
        .fetch_all(&mut *db)
        .await
        .unwrap();
        eprintln!("defaults {plan:?}");
        assert!(
            plan.iter()
                .any(|r| r.3.contains("workspace_defaults_by_folder"))
        );
        let (result, work) = count_sqlite_steps(
            &mut store,
            async |s| s.0.connection_mut().await,
            async |s| s.read().await,
        )
        .await
        .unwrap();
        let rows = result.unwrap().folders;
        assert_eq!(rows.len(), usize::try_from(size).unwrap());
        assert!(rows.windows(2).all(|w| w[0].0 < w[1].0));
        eprintln!("defaults {size} steps={work}");
        assert!(work > 0 && work < 20 * rows.len());
    }
}
