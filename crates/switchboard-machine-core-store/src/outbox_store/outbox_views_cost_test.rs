use super::*;
use crate::{
    MachineLocalStore, NewOutboxItem, OutboxAccepted, OutboxWriteOutcome,
    sqlite_steps::count_sqlite_steps,
};
use serde_json::json;
use workspace_model::ChangePosition;

#[tokio::test]
async fn caller_views_seek_past_other_callers_and_limit_answers() {
    let mut costs = Vec::new();
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store = MachineLocalStore::open(&root.path().join(crate::MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
        let caller: Caller = serde_json::from_value(json!({
            "kind":"session",
            "value":{"machineId":"019abcde-f001-7a23-8b45-6789abcdef21","sessionId":"owner"}
        }))
        .unwrap();
        let id = "019abcde-f001-7a23-8b45-6789abcdef22";
        let write = NewOutboxItem {
            request: id.parse().unwrap(),
            caller: caller.clone(),
            flush_at_ms: 60_000,
            notify_sender: true,
            payload: serde_json::from_value(json!({
                "kind":"workspace",
                "request":{
                    "requestId":id,
                    "workspaceId":"019abcde-f001-7a23-8b45-6789abcdef23",
                    "operation":{"kind":"threadPost","threadId":"019abcde-f001-7a23-8b45-6789abcdef24","body":"hello","addressees":[]}
                }
            })).unwrap()
        };
        let mut outbox = MacOutbox::new(&mut store);
        outbox.insert(&write, 1).await.unwrap();
        outbox
            .mark_sent(std::slice::from_ref(&write.request), 60_000)
            .await
            .unwrap();
        let answer = OutboxWriteOutcome::from_accepted(
            &write.payload,
            OutboxAccepted::ThreadPost {
                post_id: "019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap(),
                position: ChangePosition::ZERO,
                actors: Vec::new(),
            },
        )
        .unwrap();
        outbox
            .record_outcome(&write.request, &answer, 60_001)
            .await
            .unwrap();
        let other=serde_json::to_string(&json!({"kind":"session","value":{"machineId":"019abcde-f001-7a23-8b45-6789abcdef21","sessionId":"other"}})).unwrap();
        let seeded = sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO outbox_items(request_id,caller_json,payload_json,item_state,flush_at_ms,expires_at_ms,outcome_json,created_at,updated_at)
            SELECT printf('019abcde-f001-7a23-8b44-%012x',n),?,json_set(payload_json,'$.requestId',printf('019abcde-f001-7a23-8b44-%012x',n)),item_state,flush_at_ms,expires_at_ms,outcome_json,created_at,updated_at+n FROM ids CROSS JOIN outbox_items WHERE request_id=?")
            .bind(size)
            .bind(other)
            .bind(id)
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(size).unwrap());
        for (sql, index) in [
            (PENDING, "outbox_items_by_caller"),
            (OUTGOING, "outbox_by_caller_answer"),
        ] {
            let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {sql}"
            )))
            .bind(serde_json::to_string(&caller).unwrap())
            .fetch_all(store.connection_mut().await.unwrap())
            .await
            .unwrap();
            eprintln!("{index} {plan:?}");
            assert!(plan.iter().any(|r| r.3.contains(index)));
            assert!(!plan.iter().any(|r| r.3.contains("TEMP B-TREE")));
        }
        let (pending, p) =
            count_sqlite_steps(&mut store, MachineLocalStore::connection_mut, async |s| {
                MacOutbox::new(s).pending_for(&caller).await
            })
            .await
            .unwrap();
        let pending = pending.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, write.request);
        let (outgoing, o) =
            count_sqlite_steps(&mut store, MachineLocalStore::connection_mut, async |s| {
                MacOutbox::new(s).outgoing_for(&caller, 1).await
            })
            .await
            .unwrap();
        let outgoing = outgoing.unwrap();
        assert_eq!(outgoing.len(), 1);
        assert_eq!(outgoing[0].request_id, write.request);
        eprintln!("outbox {size} pending={p} outgoing={o}");
        assert!(p > 0 && o > 0);
        costs.push((p, o));
    }
    assert!(costs[1].0 < 2 * costs[0].0 && costs[1].1 < 2 * costs[0].1);
}
