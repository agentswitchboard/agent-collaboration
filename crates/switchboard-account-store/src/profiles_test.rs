//! SQLITE-COST-01. Explain the checked statements and count the actual methods' VM steps.
use super::*;
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::{ProfileHomeKind, ProfileLabel};

const LOAD:&str="EXPLAIN QUERY PLAN SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE id=?";
const LIST:&str="EXPLAIN QUERY PLAN SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE harness=? ORDER BY id";
const SAVE:&str="EXPLAIN QUERY PLAN INSERT INTO account_profiles
                    (id, harness, label, home_kind, credential_class, owner_person_id,
                     organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                     principal_slot_id, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                    label=excluded.label, admin_status=excluded.admin_status,
                    credit_usage_policy=excluded.credit_usage_policy,
                    weekly_quota_floor_bps=excluded.weekly_quota_floor_bps,
                    principal_slot_id=excluded.principal_slot_id, updated_at=excluded.updated_at
                 WHERE harness=excluded.harness AND credential_class=excluded.credential_class
                   AND owner_person_id IS excluded.owner_person_id
                   AND organization_id IS excluded.organization_id
                   AND workspace_id IS excluded.workspace_id AND home_kind=excluded.home_kind
                   AND created_at=excluded.created_at AND updated_at<=excluded.updated_at";
const SET: &str =
    "EXPLAIN QUERY PLAN UPDATE account_profiles SET credit_usage_policy=?, updated_at=?
                 WHERE id=? AND updated_at<=?";

async fn check_plans(store: &AccountStore, key: &str) {
    let mut db = store.connection.lock().await;
    for sql in [LOAD, LIST, SAVE, SET] {
        let query = sqlx::query(sql);
        let query = match sql {
            LOAD => query.bind(key),
            LIST => query.bind("codex"),
            SET => query.bind("allow").bind(2_i64).bind(key).bind(2_i64),
            SAVE => query
                .bind(key)
                .bind("codex")
                .bind("late")
                .bind("managed_isolated")
                .bind("personal")
                .bind(key)
                .bind(None::<String>)
                .bind(None::<String>)
                .bind("enabled")
                .bind(None::<i64>)
                .bind("allow")
                .bind(None::<String>)
                .bind(1_i64)
                .bind(2_i64),
            _ => panic!("unrecognized profile statement"),
        };
        let plan = query
            .fetch_all(&mut *db)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{sql} => {plan:?}");
        assert!(!plan.iter().any(|s| s.contains("SCAN")));
        if sql == LIST {
            // The unique (harness,label) index isolates matches. Only those matches
            // feed the temporary B-tree required for id order.
            assert!(
                plan.iter()
                    .any(|s| s.contains("SEARCH account_profiles") && s.contains("harness=?"))
            );
            assert!(
                plan.iter()
                    .any(|s| s.contains("USE TEMP B-TREE FOR ORDER BY"))
            );
        } else if sql != SAVE {
            // SQLite may emit no plan rows for a single VALUES upsert.
            assert!(
                plan.iter()
                    .any(|s| s.contains("SEARCH account_profiles") && s.contains("id=?"))
            );
        }
    }
}

fn personal_profile(id: AccountProfileId, label: &str) -> AccountProfile {
    AccountProfile {
        profile_id: id,
        harness: AccountHarnessKind::Codex,
        label: ProfileLabel::try_from(label.to_owned()).unwrap(),
        home: ProfileHomeKind::ManagedIsolated,
        credential: CredentialClass::Personal {
            owner_person_id: String::from(id).parse().unwrap(),
        },
        admin_status: ProfileAdminStatus::Enabled,
        weekly_quota_floor_bps: None,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        principal_slot_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

async fn profile_work(count: i64) -> [usize; 6] {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(crate::HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let id = AccountProfileId::new_v7(9000, [2; 10]);
    let missing = AccountProfileId::new_v7(9001, [3; 10]);
    let mut row = personal_profile(id, "late");
    let counter = Arc::new(AtomicUsize::new(0));
    let steps = || counter.swap(0, Ordering::Relaxed);
    {
        let mut db = store.connection.lock().await;
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
INSERT INTO account_profiles(id,harness,label,home_kind,credential_class,owner_person_id,admin_status,created_at,updated_at)
SELECT printf('00000000-0001-7a23-8b45-%012x',i),'claude',printf('other-%d',i),'managed_isolated','personal',?,'enabled',1,1 FROM ids")
.bind(count).bind(String::from(id)).execute(&mut *db).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM account_profiles")
                .fetch_one(&mut *db)
                .await
                .unwrap(),
            count
        );
        let ticks = counter.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                ticks.fetch_add(1, Ordering::Relaxed);
                true
            });
    }
    check_plans(&store, &String::from(id)).await;
    steps();
    store.save_profile(&row).await.unwrap();
    let insert = steps();
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    let hit = steps();
    assert_eq!(store.load_profile(missing).await.unwrap(), None);
    let miss = steps();
    row.credit_usage_policy = CreditUsagePolicy::Allow;
    row.updated_at_ms = 2;
    store
        .set_credit_usage_policy(id, row.credit_usage_policy, 2)
        .await
        .unwrap();
    let update = steps();
    assert_eq!(
        store.list_profiles(row.harness).await.unwrap().as_slice(),
        std::slice::from_ref(&row)
    );
    let list = steps();
    row.credit_usage_policy = CreditUsagePolicy::Disallow;
    store.save_profile(&row).await.unwrap();
    let replace = steps();
    store
        .connection
        .lock()
        .await
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    assert_eq!(store.load_profile(id).await.unwrap(), Some(row));
    let work = [insert, hit, miss, update, list, replace];
    eprintln!("unrelated={count} VM steps [insert,hit,miss,update,list,replace]={work:?}");
    work
}

#[tokio::test]
async fn profile_queries_isolate_unrelated_harness_growth() {
    let small = profile_work(100).await;
    let large = profile_work(5000).await;
    for (a, b) in small.into_iter().zip(large) {
        assert!(a > 0 && b > 0 && b < 2 * a, "{a} -> {b}");
    }
}

#[tokio::test]
async fn full_disk_autocommit_recovers_on_the_same_account_connection() {
    let root = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&root.path().join(crate::HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    use sqlx::error::DatabaseError as _;
    let prior = personal_profile(AccountProfileId::new_v7(9000, [1; 10]), "prior");
    let row = personal_profile(AccountProfileId::new_v7(9001, [2; 10]), "retry");
    store.save_profile(&prior).await.unwrap();
    // Force page allocation inside the real INSERT, even when its leaf has spare space.
    let original: i64 = {
        let mut db = store.connection.lock().await;
        sqlx::query("CREATE TABLE full_probe(payload BLOB)")
            .execute(&mut *db)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER force_full AFTER INSERT ON account_profiles BEGIN INSERT INTO full_probe VALUES(zeroblob(4194304)); END").execute(&mut *db).await.unwrap();
        let original = sqlx::query_scalar("PRAGMA max_page_count")
            .fetch_one(&mut *db)
            .await
            .unwrap();
        sqlx::query("PRAGMA max_page_count = 1")
            .execute(&mut *db)
            .await
            .unwrap();
        original
    };
    assert!(matches!(store.save_profile(&row).await, Err(Unavailable)));
    {
        // The port erases the database code. Read it before issuing any more SQL.
        let mut db = store.connection.lock().await;
        let error = db.lock_handle().await.unwrap().last_error().unwrap();
        assert_eq!(error.code().as_deref(), Some("13"));
        let restored: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "PRAGMA max_page_count = {original}"
        )))
        .fetch_one(&mut *db)
        .await
        .unwrap();
        assert_eq!(restored, original);
    }
    assert_eq!(store.load_profile(row.profile_id).await.unwrap(), None);
    store.save_profile(&row).await.unwrap();
    assert_eq!(store.load_profile(row.profile_id).await.unwrap(), Some(row));
    assert_eq!(
        store.load_profile(prior.profile_id).await.unwrap(),
        Some(prior)
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(&mut *store.connection.lock().await)
            .await
            .unwrap(),
        "ok"
    );
    store.close().await.unwrap();
}
