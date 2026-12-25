use crate::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use sqlx::Connection;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    CreditUsagePolicy, HarnessAuthMethod, ObservationId, ProfileAdminStatus,
    QuotaRunRateObservation,
};

pub(crate) fn profile(seed: u8) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [seed; 10]),
        harness: AccountHarnessKind::Codex,
        label: format!("fixture-{seed}").try_into().unwrap(),
        owner_person_id: String::from(AccountProfileId::new_v7(2, [1; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        principal_slot_id: None,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

pub(crate) async fn set_step_counter(store: &AccountStore, counter: Option<&Arc<AtomicUsize>>) {
    // Hold both checkouts until the handlers are installed, so every read is counted.
    let mut first = store.readers.acquire().await.unwrap();
    let mut second = store.readers.acquire().await.unwrap();
    let mut writer = store.connection.lock().await;
    for db in [&mut *first, &mut *second, &mut *writer] {
        if let Some(counter) = counter {
            // Open the schema on both connections before measuring query work.
            sqlx::query("SELECT id FROM account_profiles LIMIT 1")
                .fetch_optional(&mut *db)
                .await
                .unwrap();
            let ticks = counter.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    ticks.fetch_add(1, Ordering::Relaxed);
                    true
                });
        } else {
            db.lock_handle().await.unwrap().remove_progress_handler();
        }
    }
}

#[tokio::test]
async fn reads_see_committed_state_while_the_writer_holds_an_uncommitted_change() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let row = profile(1);
    let id = row.profile_id;
    store.save_profile(&row).await.unwrap();
    let obs = QuotaRunRateObservation {
        observed_at_ms: 2,
        window_minutes: 300,
        reset_at_ms: 500,
        remaining_bps: 8000,
    };
    store
        .record_run_rate_observation(ObservationId::new_v7(2, [1; 10]), id, obs, 2)
        .await
        .unwrap();
    {
        let mut writer = store.connection.lock().await;
        let mut write = writer.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("UPDATE account_profiles SET label='uncommitted'")
            .execute(&mut *write)
            .await
            .unwrap();
        assert_eq!(
            store.list_profiles(row.harness).await.unwrap().as_slice(),
            std::slice::from_ref(&row)
        );
        assert_eq!(
            store
                .account_inventory(None)
                .await
                .unwrap()
                .profiles
                .as_slice(),
            std::slice::from_ref(&row)
        );
        assert_eq!(store.count_organization_accounts(None).await.unwrap(), 0);
        assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
        assert_eq!(
            store
                .load_run_rate_span(id, 300, 500, 2)
                .await
                .unwrap()
                .unwrap()
                .last,
            obs
        );
        assert!(
            store
                .list_projections(row.harness)
                .await
                .unwrap()
                .is_empty()
        );
        write.rollback().await.unwrap();
    }
    let mut read = store.readers.begin().await.unwrap();
    let label = "SELECT label FROM account_profiles";
    let previous: String = sqlx::query_scalar(label)
        .fetch_one(&mut *read)
        .await
        .unwrap();
    let mut next = row;
    next.label = "committed".to_owned().try_into().unwrap();
    next.updated_at_ms = 3;
    store.save_profile(&next).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>(label)
            .fetch_one(&mut *read)
            .await
            .unwrap(),
        previous
    );
    assert_eq!(store.load_profile(id).await.unwrap(), Some(next));
    read.commit().await.unwrap();
    assert!(
        sqlx::query("DELETE FROM account_profiles")
            .execute(&store.readers)
            .await
            .is_err()
    );
    store.close().await.unwrap();
}
