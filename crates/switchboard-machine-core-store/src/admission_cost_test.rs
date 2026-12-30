use super::*;
use crate::sqlite_steps::count_sqlite_steps;

#[tokio::test]
async fn expiry_seeks_only_candidates_and_inventory_tracks_returned_rows() {
    let mut costs = Vec::new();
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store =
            PendingSessionAdmissionStore::open(&root.path().join(crate::MACHINE_LOCAL_DATABASE))
                .await
                .unwrap();
        let db = store.0.connection_mut().await.unwrap();
        let stamp = "2030-01-01T00:00:00.000000000Z";
        let seeded = sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO pending_session_admissions(pending_admission_id,approval_id,agent_session_id,endpoint_service_id,endpoint_id,harness,workspace_id,machine_id,enrollment_id,organization_id,expires_at,created_at,updated_at)
            SELECT printf('019abcde-f001-7a23-8b44-%012x',n),printf('019abcde-f001-7a23-8b45-%012x',n),'chat-'||n,'service','codex-local','codex',
 '019abcde-f001-7a23-8b45-6789abcdef24','019abcde-f001-7a23-8b45-6789abcdef21','019abcde-f001-7a23-8b45-6789abcdef23','019abcde-f001-7a23-8b45-6789abcdef22',
            CASE WHEN n=0 THEN ?2 ELSE '2031-01-01T00:00:00.000000000Z' END,?2,?2 FROM ids")
            .bind(size)
            .bind(stamp)
            .execute(&mut *db)
            .await
            .unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(size).unwrap() + 1);
        for (sql, arg, index) in [
            (LIST_ADMISSIONS, None, "pending_admissions_by_creation"),
            (
                EXPIRED_CANDIDATES,
                Some(stamp),
                "pending_admissions_by_expiry",
            ),
            (
                DELETE_EXPIRED,
                Some(r#"["019abcde-f001-7a23-8b44-000000000000"]"#),
                "sqlite_autoindex_pending_session_admissions_1",
            ),
        ] {
            let mut q = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {sql}"
            )));
            if let Some(arg) = arg {
                q = q.bind(arg);
            }
            let plan = q.fetch_all(&mut *db).await.unwrap();
            eprintln!("{index} {plan:?}");
            assert!(plan.iter().any(|r| r.3.contains(index)));
            assert!(!plan.iter().any(|r| r.3.contains("TEMP B-TREE")));
        }
        let (listed, list) = count_sqlite_steps(
            &mut store,
            async |s| s.0.connection_mut().await,
            async |s| s.list().await,
        )
        .await
        .unwrap();
        assert_eq!(listed.unwrap().len(), usize::try_from(size).unwrap() + 1);
        let now = stamp.parse().unwrap();
        let (removed, prune) = count_sqlite_steps(
            &mut store,
            async |s| s.0.connection_mut().await,
            async |s| s.prune_expired(now).await,
        )
        .await
        .unwrap();
        assert_eq!(removed.unwrap(), 1);
        let survivors = store.list().await.unwrap();
        assert_eq!(survivors.len(), usize::try_from(size).unwrap());
        assert!(survivors.iter().all(|r| r.expires_at > now));
        eprintln!("admissions {size} list={list} prune={prune}");
        assert!(list > 0 && prune > 0 && list < 40 * (survivors.len() + 1));
        costs.push(prune);
    }
    assert!(costs[1] < 2 * costs[0]);
}
