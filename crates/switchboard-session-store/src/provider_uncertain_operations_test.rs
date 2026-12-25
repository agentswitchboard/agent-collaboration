#![forbid(unsafe_code)]

use super::*;
use serde_json::json;
use switchboard_session_store_contracts::ProviderOperationAdmission;

#[tokio::test]
async fn unpinned_create_is_excluded_only_from_recovery_and_only_if_otherwise_valid() {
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
        .execute(&mut store.connection)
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

    let scan = store
        .stored_uncertain_operations_scan(&binding)
        .await
        .unwrap();
    assert_eq!(scan.skipped_legacy_unpinned_creates, 1);
    let rows = store.stored_uncertain_operations(&binding).await.unwrap();
    assert_eq!(scan.operations, rows);
    assert_eq!(
        rows,
        [StoredUncertainOperation {
            operation: second.operation_id,
            kind: ProviderOperationKind::ConversationCreate,
            antigravity_account_id: Some(pin),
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
            .execute(&mut store.connection)
            .await
            .unwrap();
        sqlx::query(damage)
            .bind(first.operation_id.as_str())
            .execute(&mut store.connection)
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
            .execute(&mut store.connection)
            .await
            .unwrap();
        sqlx::query("RELEASE damaged_row")
            .execute(&mut store.connection)
            .await
            .unwrap();
    }
    store.close().await.unwrap();
}

#[tokio::test]
async fn a_reserved_custom_name_remains_readable_in_operation_recovery() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let binding: ProviderBindingIdentity = serde_json::from_value(json!({
        "endpoint": {"endpointId":"acp-example-local","serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
        "bindingId":"fixture-binding",
        "runtime":{"provider":{"custom":{"id":"example","name":"Claude"}},"runtimeName":"fixture","runtimeVersion":"1"},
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

    store
        .admit_with_target(first.clone(), None, Some(2), None, || true)
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut reopened = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let rows = reopened
        .stored_uncertain_operations(&binding)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].operation, first.operation_id);
}
