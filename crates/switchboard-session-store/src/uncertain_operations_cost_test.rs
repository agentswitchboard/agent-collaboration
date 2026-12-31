use super::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store_contracts::ProviderOperationAdmission;

#[tokio::test]
async fn uncertainty_ignores_completed_history() {
    let mut costs = Vec::new();
    for size in [100, 5000] {
        let root = tempfile::tempdir().unwrap();
        let mut store =
            ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
                .await
                .unwrap();
        let binding: ProviderBindingIdentity = serde_json::from_value(json!({
        "endpoint": {"endpointId":"antigravity-local","serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
        "bindingId":"fixture-binding",
        "runtime":{"provider":"antigravity","runtimeName":"fixture","runtimeVersion":"1"},
        "transport":"stdioAcp",
        "generation":{"serviceEpoch":"019abcde-f001-7a23-8b45-6789abcdef21","generation":1},
        "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
 })).unwrap();
        let prompt = ProviderOperationAdmission {
            operation_id: "019abcde-f001-7a23-8b45-6789abcdef22"
                .to_owned()
                .try_into()
                .unwrap(),
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: binding.clone(),
            },
            admitted_at_ms: 1,
        };
        store.admit(prompt.clone()).await.unwrap();
        store
            .mark_may_have_dispatched(&prompt.operation_id, 2)
            .await
            .unwrap();
        let seeded = sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
            INSERT INTO provider_operations(operation_id,operation_kind,binding_json,stage,effect,reconciliation_state,admitted_at_ms,dispatched_at_ms,terminal_at_ms,updated_at_ms)
            SELECT printf('019abcde-f001-7a23-8b44-%012x',n),operation_kind,binding_json,'terminal','applied','confirmed',1,2,3,3 FROM ids CROSS JOIN provider_operations WHERE operation_id=?")
            .bind(size)
            .bind(prompt.operation_id.as_str())
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(size).unwrap());
        let plan = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {UNCERTAIN}"
        )))
        .bind("unknown")
        .bind("conversationPrompt")
        .bind("conversationCreate")
        .bind("terminal")
        .bind("notReconcilable")
        .fetch_all(store.connection_mut().await.unwrap())
        .await
        .unwrap();
        eprintln!("uncertainty {plan:?}");
        assert!(
            plan.iter()
                .any(|r| r.3.contains("provider_operations_by_effect"))
        );
        assert!(!plan.iter().any(|r| r.3.contains("TEMP B-TREE")));
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let rows = store.stored_uncertain_operations(&binding).await.unwrap();
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        let work = steps.load(Ordering::Relaxed);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].operation, prompt.operation_id);
        eprintln!("uncertainty {size} steps={work}");
        assert!(work > 0);
        costs.push(work);
    }
    assert!(costs[1] < 2 * costs[0]);
}
