use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};

async fn released_database(
    path: &std::path::Path,
) -> Result<SqliteConnection, Box<dyn std::error::Error>> {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .pragma("auto_vacuum", "INCREMENTAL"),
    )
    .await?;
    let shipped = Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version <= 20261228000002)
            .cloned()
            .collect(),
    );
    shipped.run(&mut db).await?;
    Ok(db)
}

fn id(n: u32) -> String {
    format!("019abcde-f001-7a23-8b45-{n:012}")
}

use collaboration_protocol::{EndpointRef, ProviderBindingIdentity};
use serde_json::json;
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";

#[tokio::test]
async fn damaged_provider_rows_leave_other_registrations_and_forks_readable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    let mut db = released_database(&path).await.unwrap();
    let attachment=json!({"machine_id":id(40),"organization_id":id(41),"enrollment_id":id(42),"workspace_id":id(43)}).to_string();
    for n in 1..=6 {
        sqlx::query(r#"INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,registration_phase,registration_attachment_json,central_session_id,desired_state,closed_at_ms)
            VALUES(?,'claude-local',?,'/fixture','{"access":"write-restricted"}','{"humanId":"creator"}','{"humanId":"approver"}',10,'registered',?,?,'closed',9)"#)
            .bind(SERVICE)
            .bind(format!("target-{n}"))
            .bind(&attachment)
            .bind(id(n))
            .execute(&mut db)
            .await
            .unwrap();
        if n <= 3 {
            sqlx::query("INSERT INTO ephemeral_side_forks VALUES(?,?,'claude-local',?,1,2)")
                .bind(id(n))
                .bind(SERVICE)
                .bind(format!("fork-{n}"))
                .execute(&mut db)
                .await
                .unwrap();
        }
    }
    for damage in [
        "UPDATE provider_session_records SET target_service_id=CAST(target_service_id AS BLOB), working_directory=CAST(working_directory AS BLOB) WHERE target_session_id='target-1'",
        "UPDATE provider_session_records SET central_session_id='broken' WHERE target_session_id='target-2'",
        "UPDATE provider_session_records SET target_session_id=CAST(x'80' AS TEXT) WHERE target_session_id='target-3'",
        "UPDATE provider_session_records SET central_session_id=CAST(central_session_id AS BLOB) WHERE target_session_id='target-4'",
        "UPDATE provider_session_records SET target_session_id=CAST(target_session_id AS BLOB) WHERE target_session_id='target-6'",
        "UPDATE ephemeral_side_forks SET harness_session_id=CAST(harness_session_id AS BLOB) WHERE harness_session_id='fork-1'",
        "UPDATE ephemeral_side_forks SET harness_session_id='' WHERE harness_session_id='fork-2'",
    ] {
        assert_eq!(
            sqlx::query(damage)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let endpoint: EndpointRef =
        serde_json::from_value(json!({"serviceId":SERVICE,"endpointId":"claude-local"})).unwrap();
    let sessions = store.list_sessions(&endpoint).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        String::from(sessions[0].target.session_id.clone()),
        "target-5"
    );
    let unsettled = store.unsettled_provider_registrations().await.unwrap();
    assert_eq!(unsettled.len(), 1);
    assert_eq!(unsettled[0].0, sessions[0].target);
    let closed = store.closed_provider_sessions(&id(42)).await.unwrap();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].target, sessions[0].target);
    assert_eq!(
        store.managed_session_ids().await.unwrap(),
        ["target-1", "target-2", "target-4", "target-5", "target-6"]
            .into_iter()
            .map(String::from)
            .collect()
    );
    assert_eq!(
        store.pending_ephemeral_forks(&endpoint).await.unwrap(),
        ["fork-3"]
    );
    store.close().await.unwrap();
}

#[tokio::test]
async fn uncertain_prompt_damage_is_scoped_without_clearing_a_dispatch_block() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    let mut db = released_database(&path).await.unwrap();
    let binding = |generation: u32| -> ProviderBindingIdentity {
        serde_json::from_value(json!({
               "endpoint": {"endpointId":"antigravity-local","serviceId":SERVICE},
               "bindingId":"fixture-binding",
               "runtime":{"provider":"antigravity","runtimeName":"fixture","runtimeVersion":"1"},
               "transport":"stdioAcp",
               "generation":{"serviceEpoch":id(22),"generation":generation},
               "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
        }))
        .unwrap()
    };
    for n in 1..=3 {
        sqlx::query("INSERT INTO provider_operations(operation_id,operation_kind,binding_json,stage,effect,reconciliation_state,admitted_at_ms,updated_at_ms) VALUES(?,'conversationPrompt',?,'mayHaveDispatched','unknown','unresolved',1,2)")
            .bind(id(n))
            .bind(serde_json::to_string(&binding(n)).unwrap())
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE provider_operations SET operation_kind=CAST(operation_kind AS BLOB) WHERE operation_id=?")
            .bind(id(1))
            .execute(&mut db)
            .await
            .unwrap();
    sqlx::query("UPDATE provider_operations SET operation_kind='broken' WHERE operation_id=?")
        .bind(id(2))
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let healthy = store
        .stored_uncertain_operations(&binding(3))
        .await
        .unwrap();
    assert_eq!(healthy.len(), 1);
    assert_eq!(healthy[0].operation.as_str(), id(3));
    for n in 1..=2 {
        assert!(matches!(
            store.stored_uncertain_operations(&binding(n)).await,
            Err(ProviderOperationStoreError::InvalidRecord)
        ));
    }
    store.close().await.unwrap();
}
