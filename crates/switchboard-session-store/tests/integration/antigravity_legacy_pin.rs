use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};
use switchboard_session_store_contracts::ProviderSessionRecord;

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture setup propagates errors, while assertions identify which pin contract failed."
)]
async fn listing_skips_both_legacy_and_corrupt_unpinned_antigravity_sessions()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await?;
    let owner: ProviderIdentity = serde_json::from_value(json!({"humanId": "fixture-owner"}))?;
    let pinned = ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        target: serde_json::from_value(json!({
            "endpoint": {
                "endpointId": "antigravity-local",
                "serviceId": "019abcde-f001-7a23-8b45-6789abcdef20"
            },
            "sessionId": "019abcde-f001-7a23-8b45-6789abcdef21"
        }))?,
        antigravity_account_id: Some("019abcde-f001-7a23-8b45-6789abcdef31".parse()?),
        working_directory: "/fixture/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    store.record_session(&pinned).await?;
    let mut legacy = pinned.clone();
    let legacy_id = "019abcde-f001-7a23-8b45-6789abcdef22";
    legacy.target.session_id = legacy_id.to_owned().try_into()?;
    legacy.antigravity_account_id = None;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path)).await?;
    let inserted = sqlx::query(
        "INSERT INTO provider_session_records (
            target_service_id,target_endpoint_id,target_session_id,working_directory,
            requested_policy_json,created_by_json,approver_json,updated_at_ms,antigravity_account_id
         ) SELECT target_service_id,target_endpoint_id,?,working_directory,
            requested_policy_json,created_by_json,approver_json,updated_at_ms,NULL
         FROM provider_session_records WHERE target_session_id=?",
    )
    .bind(legacy_id)
    .bind(String::from(pinned.target.session_id.clone()))
    .execute(&mut db)
    .await?;
    assert_eq!(inserted.rows_affected(), 1);

    let endpoint = &legacy.target.endpoint;
    assert_eq!(store.list_sessions(endpoint).await?, vec![pinned.clone()]);
    assert!(matches!(
        store.session_record(&legacy.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    assert!(matches!(
        store.record_session(&legacy).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));

    sqlx::query("UPDATE provider_session_records SET updated_at_ms=-1 WHERE target_session_id=?")
        .bind(legacy_id)
        .execute(&mut db)
        .await?;
    assert_eq!(store.list_sessions(endpoint).await?, vec![pinned]);
    assert!(matches!(
        store.session_record(&legacy.target).await,
        Err(ProviderOperationStoreError::InvalidRecord)
    ));
    db.close().await?;
    store.close().await?;
    Ok(())
}
