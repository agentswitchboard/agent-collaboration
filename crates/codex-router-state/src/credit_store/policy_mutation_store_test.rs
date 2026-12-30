use super::*;
use crate::account::{AccountRecord, AccountStatus};
use crate::sqlite::AsyncSqliteStateStore;
use codex_router_core::provider::Provider;

#[tokio::test]
async fn full_disk_credit_policy_can_retry_on_the_same_mutation_store() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state.sqlite");
    let state = AsyncSqliteStateStore::open(&path).await.unwrap();
    let id = AccountId::new("acct_credit").unwrap();
    state
        .upsert_account(
            &AccountRecord::new(
                Provider::Openai,
                id.clone(),
                "credit",
                AccountStatus::Enabled,
            )
            .with_active_credential_generation(1),
        )
        .await
        .unwrap();
    let mutation = AsyncCreditUsagePolicyMutationStore::open(&path)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE full_probe(payload BLOB)")
        .execute(&mutation.pool)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER force_full BEFORE INSERT ON account_credit_policies BEGIN INSERT INTO full_probe VALUES(zeroblob(4194304)); END").execute(&mutation.pool).await.unwrap();
    sqlx::query("PRAGMA max_page_count = 1")
        .execute(&mutation.pool)
        .await
        .unwrap();
    let error = mutation
        .save_account_credit_usage_policy(&id, Some(1), CreditUsagePolicy::Allow)
        .await
        .unwrap_err();
    assert!(
        matches!(error,StateStoreError::Sqlite { ref message } if message.contains("13")),
        "{error:?}"
    );
    assert_eq!(
        state.load_account_credit_usage_policy(&id).await.unwrap(),
        CreditUsagePolicy::Disallow
    );
    sqlx::query("PRAGMA max_page_count = 1073741823")
        .execute(&mutation.pool)
        .await
        .unwrap();
    mutation
        .save_account_credit_usage_policy(&id, Some(1), CreditUsagePolicy::Allow)
        .await
        .unwrap();
    assert_eq!(
        state.load_account_credit_usage_policy(&id).await.unwrap(),
        CreditUsagePolicy::Allow
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(&mutation.pool)
            .await
            .unwrap(),
        "ok"
    );
    mutation.close().await;
    state.close().await.unwrap();
}
