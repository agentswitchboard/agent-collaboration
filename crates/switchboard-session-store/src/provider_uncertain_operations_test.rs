#![forbid(unsafe_code)]

use super::*;
use serde_json::json;
use switchboard_session_store_contracts::ProviderOperationAdmission;

#[tokio::test]
async fn an_unknown_create_never_holds_work_back_and_a_damaged_prompt_is_not_skipped() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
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
    let admission = |id: &str| ProviderOperationAdmission {
        operation_id: id.to_owned().try_into().unwrap(),
        operation_kind: ProviderOperationKind::ConversationCreate,
        binding: ConversationBindingIdentity::ExternalProvider {
            binding: binding.clone(),
        },
        admitted_at_ms: 1,
    };
    let first = admission("019abcde-f001-7a23-8b45-6789abcdef22");
    let second = admission("019abcde-f001-7a23-8b45-6789abcdef23");
    let pin = "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap();
    assert!(matches!(
        store.admit(first.clone()).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    for row in [&first, &second] {
        store
            .admit_with_target(row.clone(), None, Some(2), Some(pin), || true)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE provider_operations SET antigravity_account_id=NULL WHERE operation_id=?")
        .bind(first.operation_id.as_str())
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
    assert!(matches!(
        store.inspect(&first.operation_id).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.mark_may_have_dispatched(&first.operation_id, 3).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));

    // However it was stored: with an account, or without one by an older version.
    assert_eq!(
        store.stored_uncertain_operations(&binding).await.unwrap(),
        []
    );

    let prompt = ProviderOperationAdmission {
        operation_kind: ProviderOperationKind::ConversationPrompt,
        ..admission("019abcde-f001-7a23-8b45-6789abcdef25")
    };
    store.admit(prompt.clone()).await.unwrap();
    store
        .mark_may_have_dispatched(&prompt.operation_id, 3)
        .await
        .unwrap();
    assert_eq!(
        store.stored_uncertain_operations(&binding).await.unwrap(),
        [StoredUncertainOperation {
            unreadable: false,
            operation: prompt.operation_id.clone(),
            kind: ProviderOperationKind::ConversationPrompt,
            antigravity_account_id: None,
            stage: ProviderOperationStage::MayHaveDispatched,
            target: None,
        }]
    );

    for damage in [
        "UPDATE provider_operations SET antigravity_account_id='malformed' WHERE operation_id=?",
        "UPDATE provider_operations SET antigravity_account_id='00000000-0000-0000-0000-000000000000' WHERE operation_id=?",
        "UPDATE provider_operations SET target_session_id='partial' WHERE operation_id=?",
        "UPDATE provider_operations SET stage='broken' WHERE operation_id=?",
        "UPDATE provider_operations SET operation_kind='broken' WHERE operation_id=?",
        "UPDATE provider_operations SET binding_json='{}' WHERE operation_id=?",
        "UPDATE provider_operations SET operation_id='broken' WHERE operation_id=?",
    ] {
        sqlx::query("SAVEPOINT damaged_row")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        sqlx::query(damage)
            .bind(prompt.operation_id.as_str())
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        assert!(
            matches!(
                store.stored_uncertain_operations(&binding).await,
                Err(ProviderOperationStoreError::InvalidRecord)
            ),
            "{damage}"
        );
        sqlx::query("ROLLBACK TO damaged_row")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        sqlx::query("RELEASE damaged_row")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
    }
    let session = |name: &str| collaboration_protocol::SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: name.to_owned().try_into().unwrap(),
    };
    let a = session("session-a");
    let b = session("session-b");
    store
        .record_target(&prompt.operation_id, &a, 4)
        .await
        .unwrap();
    let other = ProviderOperationAdmission {
        operation_kind: ProviderOperationKind::ConversationPrompt,
        ..admission("019abcde-f001-7a23-8b45-6789abcdef26")
    };
    store
        .admit_with_target(other, Some(&b), Some(5), None, || true)
        .await
        .unwrap();
    for damage in [
        "operation_id='broken'",
        "stage='broken'",
        "binding_json='broken'",
        "operation_kind='broken'",
        "antigravity_account_id='broken'",
        "operation_id=CAST(operation_id AS BLOB)",
        "stage=CAST(stage AS BLOB)",
        "binding_json=CAST(binding_json AS BLOB)",
        "operation_kind=CAST(operation_kind AS BLOB)",
        "antigravity_account_id=x'80'",
        "target_service_id=CAST(target_service_id AS BLOB)",
        "target_endpoint_id=CAST(target_endpoint_id AS BLOB)",
        "target_session_id=CAST(target_session_id AS BLOB)",
    ] {
        sqlx::query("SAVEPOINT scoped")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let changed = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE provider_operations SET {damage} WHERE operation_id=?"
        )))
        .bind(prompt.operation_id.as_str())
        .execute(store.connection_mut().await.unwrap())
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1, "{damage}");
        let rows = store.stored_uncertain_operations(&binding).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .any(|row| row.unreadable && row.target.as_ref() == Some(&a))
        );
        assert!(
            rows.iter()
                .any(|row| !row.unreadable && row.target.as_ref() == Some(&b))
        );
        let mut different = binding.clone();
        different.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
        assert!(
            store
                .stored_uncertain_operations(&different)
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("ROLLBACK TO scoped")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        sqlx::query("RELEASE scoped")
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
    }
    store.close().await.unwrap();
}

#[tokio::test]
async fn two_corrupt_ids_keep_distinct_blockers_after_reopening() {
    for same_session in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("operations.sqlite");
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        let target = |name: &str| -> collaboration_protocol::SessionRef {
            serde_json::from_value(json!({"endpoint":{"endpointId":"claude-local","serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},"sessionId":name})).unwrap()
        };
        let a = target("session-a");
        let b = if same_session {
            a.clone()
        } else {
            target("session-b")
        };
        let binding = crate::write_fixture::prompt_admission(&a, 1).binding;
        let binding = binding.external_provider().unwrap();
        for (n, session) in [(1, &a), (2, &b)] {
            let row = crate::write_fixture::prompt_admission(session, n);
            let id = row.operation_id.clone();
            store
                .admit_with_target(row, Some(session), Some(2), None, || true)
                .await
                .unwrap()
                .unwrap();
            sqlx::query("UPDATE provider_operations SET operation_id=? WHERE operation_id=?")
                .bind(format!("broken-{n}"))
                .bind(id.as_str())
                .execute(store.connection_mut().await.unwrap())
                .await
                .unwrap();
        }
        store.close().await.unwrap();
        let mut reopened = ProviderOperationStore::open(&path).await.unwrap();
        let blockers = reopened.unknown_operations(binding).await.unwrap();
        assert_eq!(blockers.len(), 2);
        assert_ne!(blockers[0].0, blockers[1].0);
        assert_eq!(blockers[0].1.as_ref(), Some(&a));
        assert_eq!(blockers[1].1.as_ref(), Some(&b));
        assert_eq!(
            reopened.unknown_operations(binding).await.unwrap(),
            blockers
        );
        for target in [&a, &b] {
            let expected: Vec<_> = blockers
                .iter()
                .filter(|(_, held)| held.as_ref() == Some(target))
                .map(|(id, _)| id.clone())
                .collect();
            assert_eq!(
                reopened
                    .blocking_uncertain_operation_ids(binding, Some(target))
                    .await
                    .unwrap(),
                expected
            );
        }
        assert!(
            reopened
                .blocking_uncertain_operation_ids(binding, Some(&target("other")))
                .await
                .unwrap()
                .is_empty()
        );
    }
}

async fn check_damaged_create(broken_binding: bool, endpoint: Option<&str>, session: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let target: collaboration_protocol::SessionRef = serde_json::from_value(json!({
        "endpoint":{"endpointId":"cursor-local","serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
        "sessionId":"healthy"
    }))
    .unwrap();
    let prompt = crate::write_fixture::prompt_admission(&target, 2);
    let binding = prompt.binding.external_provider().unwrap().clone();
    let record = crate::write_fixture::seed_damaged_create(
        &mut store,
        &binding,
        broken_binding,
        endpoint,
        session,
    )
    .await;
    store.close().await.unwrap();

    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(store.session_record(&target).await.unwrap(), Some(record));
    let mut other = binding.clone();
    other.endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    for runtime in [&binding, &other] {
        assert!(
            store
                .stored_uncertain_operations(runtime)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(store.unknown_operations(runtime).await.unwrap().is_empty());
        assert!(
            store
                .blocking_uncertain_operation_ids(runtime, Some(&target))
                .await
                .unwrap()
                .is_empty()
        );
    }
    let prompt_id = prompt.operation_id.clone();
    store
        .admit_with_target(prompt, Some(&target), Some(12), None, || true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        store.inspect(&prompt_id).await.unwrap().unwrap().target,
        Some(target)
    );
    store.close().await.unwrap();
}

#[tokio::test]
async fn damaged_create_with_unreadable_binding_and_no_target_is_nonblocking() {
    check_damaged_create(true, None, None).await;
}
#[tokio::test]
async fn damaged_create_with_unreadable_binding_and_local_target_is_nonblocking() {
    check_damaged_create(true, Some("cursor-local"), Some("healthy")).await;
}
#[tokio::test]
async fn damaged_create_with_partial_target_is_nonblocking() {
    check_damaged_create(false, None, Some("partial")).await;
}
#[tokio::test]
async fn damaged_create_with_mismatched_target_is_nonblocking() {
    check_damaged_create(false, Some("claude-local"), Some("healthy")).await;
}
