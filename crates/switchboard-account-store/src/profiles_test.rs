//! SQLITE-COST-01. Explain the checked statements and count the actual methods' VM steps.
use super::*;
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::{HarnessAuthMethod, ProfileLabel};

const LOAD: &str = r#"EXPLAIN QUERY PLAN SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE id=? AND owner_person_id IS NOT NULL"#;
const LIST: &str = r#"EXPLAIN QUERY PLAN SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE harness=? AND owner_person_id IS NOT NULL ORDER BY id"#;
const COUNT_ORGANIZATION: &str = r#"EXPLAIN QUERY PLAN SELECT COUNT(*) AS "count!: i64" FROM account_profiles
                       WHERE harness=? AND owner_person_id IS NULL"#;
const SAVE:&str="EXPLAIN QUERY PLAN INSERT INTO account_profiles
                    (id, harness, label, owner_person_id, auth_method,
                     admin_status, weekly_quota_floor_bps, credit_usage_policy,
                     principal_slot_id, local_principal_digest, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                    label=excluded.label, admin_status=excluded.admin_status,
                    credit_usage_policy=excluded.credit_usage_policy,
                    weekly_quota_floor_bps=excluded.weekly_quota_floor_bps,
                    principal_slot_id=excluded.principal_slot_id,
                    local_principal_digest=excluded.local_principal_digest,
                    updated_at=excluded.updated_at
                 WHERE harness=excluded.harness AND owner_person_id=excluded.owner_person_id
                   AND auth_method=excluded.auth_method
                   AND (local_principal_digest IS NULL OR local_principal_digest=excluded.local_principal_digest)
                   AND created_at=excluded.created_at AND updated_at<=excluded.updated_at";
const CONTAINS: &str = "EXPLAIN QUERY PLAN SELECT id FROM account_profiles WHERE id=?";
const SET_PRINCIPAL: &str = "EXPLAIN QUERY PLAN UPDATE account_profiles
             SET local_principal_digest=?, principal_slot_id=?, updated_at=?
             WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?
               AND (local_principal_digest IS NULL OR local_principal_digest=?)
               AND (principal_slot_id IS NULL OR principal_slot_id=?)";
const SET_POLICY: &str = "EXPLAIN QUERY PLAN UPDATE account_profiles
             SET credit_usage_policy=COALESCE(?,credit_usage_policy),
                 weekly_quota_floor_bps=CASE WHEN ? THEN ? ELSE weekly_quota_floor_bps END,
                 updated_at=?
             WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?";
const SET_ADMIN: &str =
    "EXPLAIN QUERY PLAN UPDATE account_profiles SET admin_status=?, updated_at=?
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?";
const SET_FLOOR: &str =
    "EXPLAIN QUERY PLAN UPDATE account_profiles SET weekly_quota_floor_bps=?, updated_at=?
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?";
const UPSERT_PROJECTION: &str = "EXPLAIN QUERY PLAN INSERT INTO profile_extension_projections
                (id, profile_id, workspace_id, bundle_revision, state,
                 applied_digest, error_code, created_at, updated_at)
             SELECT ?, id, ?, ?, ?, ?, ?, ?, ?
             FROM account_profiles WHERE id=? AND owner_person_id IS NOT NULL
             ON CONFLICT(profile_id, workspace_id) DO UPDATE SET
                bundle_revision=excluded.bundle_revision, state=excluded.state,
                applied_digest=excluded.applied_digest, error_code=excluded.error_code,
                updated_at=excluded.updated_at
             WHERE bundle_revision<=excluded.bundle_revision AND updated_at<=excluded.updated_at";
const LIST_PROJECTIONS: &str = "EXPLAIN QUERY PLAN SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.harness=? AND p.owner_person_id IS NOT NULL ORDER BY x.profile_id, x.workspace_id";
const ALL_PROFILES: &str = r#"EXPLAIN QUERY PLAN SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE owner_person_id IS NOT NULL"#;
const ALL_ORGANIZATION: &str = r#"EXPLAIN QUERY PLAN SELECT COUNT(*) AS "count!: i64" FROM account_profiles WHERE owner_person_id IS NULL"#;
const ALL_PROJECTIONS: &str =
    "EXPLAIN QUERY PLAN SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.owner_person_id IS NOT NULL";
const SET: &str =
    "EXPLAIN QUERY PLAN UPDATE account_profiles SET credit_usage_policy=?, updated_at=?
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?";

async fn check_plans(store: &AccountStore, key: &str) {
    let mut db = store.connection.lock().await;
    for sql in [LOAD, LIST, COUNT_ORGANIZATION, SAVE, SET] {
        let query = sqlx::query(sql);
        let query = match sql {
            LOAD => query.bind(key),
            LIST | COUNT_ORGANIZATION => query.bind("codex"),
            SET => query.bind("allow").bind(2_i64).bind(key).bind(2_i64),
            SAVE => query
                .bind(key)
                .bind("codex")
                .bind("late")
                .bind(key)
                .bind("oauth")
                .bind("enabled")
                .bind(None::<i64>)
                .bind("allow")
                .bind(None::<String>)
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
        if sql == LIST || sql == COUNT_ORGANIZATION {
            // The unique (harness,label) index isolates matches. Only those matches
            // feed the temporary B-tree required for id order.
            assert!(
                plan.iter()
                    .any(|s| s.contains("SEARCH account_profiles") && s.contains("harness=?"))
            );
            if sql == LIST {
                assert!(
                    plan.iter()
                        .any(|s| s.contains("USE TEMP B-TREE FOR ORDER BY"))
                );
            }
        } else if sql != SAVE {
            // SQLite may emit no plan rows for a single VALUES upsert.
            assert!(
                plan.iter()
                    .any(|s| s.contains("SEARCH account_profiles") && s.contains("id=?"))
            );
        }
    }
}

async fn profile_work(count: i64) -> [usize; 7] {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(crate::HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let id = AccountProfileId::new_v7(9000, [2; 10]);
    let missing = AccountProfileId::new_v7(9001, [3; 10]);
    let mut row = AccountProfile {
        profile_id: id,
        harness: AccountHarnessKind::Codex,
        label: ProfileLabel::try_from("late".to_owned()).unwrap(),
        owner_person_id: String::from(id).parse().unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        weekly_quota_floor_bps: None,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        principal_slot_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let counter = Arc::new(AtomicUsize::new(0));
    let steps = || counter.swap(0, Ordering::Relaxed);
    {
        let mut db = store.connection.lock().await;
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
INSERT INTO account_profiles(id,harness,label,auth_method,owner_person_id,admin_status,created_at,updated_at)
SELECT printf('00000000-0001-7a23-8b45-%012x',i),'claude',printf('other-%d',i),'oauth',?,'enabled',1,1 FROM ids")
.bind(count).bind(String::from(id)).execute(&mut *db).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM account_profiles")
                .fetch_one(&mut *db)
                .await
                .unwrap(),
            count
        );
    }
    crate::store_test::set_step_counter(&store, Some(&counter)).await;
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
    assert_eq!(
        store
            .count_organization_accounts(Some(row.harness))
            .await
            .unwrap(),
        0
    );
    let organization_count = steps();
    row.credit_usage_policy = CreditUsagePolicy::Disallow;
    store.save_profile(&row).await.unwrap();
    let replace = steps();
    crate::store_test::set_step_counter(&store, None).await;
    assert_eq!(store.load_profile(id).await.unwrap(), Some(row));
    let work = [insert, hit, miss, update, list, organization_count, replace];
    eprintln!(
        "unrelated={count} VM steps [insert,hit,miss,update,list,organization_count,replace]={work:?}"
    );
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

async fn plan(store: &AccountStore, sql: &'static str) -> Vec<String> {
    // SQLite plans the statement alike whatever its parameters hold; unbound ones are null.
    let mut db = store.connection.lock().await;
    let plan = sqlx::query(sql)
        .fetch_all(&mut *db)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>();
    eprintln!("{sql} => {plan:?}");
    plan
}

/// `count` Claude accounts, each with one projection, and the counter of all VM steps.
async fn filled(count: i64) -> (tempfile::TempDir, AccountStore, Arc<AtomicUsize>) {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(crate::HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    {
        let mut db = store.connection.lock().await;
        let person = String::from(AccountProfileId::new_v7(9000, [2; 10]));
        for sql in [
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?1)
             INSERT INTO account_profiles(id,harness,label,auth_method,owner_person_id,admin_status,created_at,updated_at)
             SELECT printf('00000000-0001-7a23-8b45-%012x',i),'claude',printf('other-%d',i),'oauth',?2,'enabled',1,1 FROM ids",
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?1)
             INSERT INTO profile_extension_projections(id,profile_id,workspace_id,bundle_revision,state,created_at,updated_at)
             SELECT printf('00000000-0002-7a23-8b45-%012x',i),printf('00000000-0001-7a23-8b45-%012x',i),?2,1,'failed',1,1 FROM ids",
        ] {
            let filled = sqlx::query(sql)
                .bind(count)
                .bind(&person)
                .execute(&mut *db)
                .await
                .unwrap();
            assert_eq!(filled.rows_affected(), u64::try_from(count).unwrap());
        }
    }
    let counter = Arc::new(AtomicUsize::new(0));
    crate::store_test::set_step_counter(&store, Some(&counter)).await;
    counter.store(0, Ordering::Relaxed);
    (dir, store, counter)
}

async fn targeted_work(count: i64) -> [usize; 9] {
    let (_dir, store, counter) = filled(count).await;
    let steps = || counter.swap(0, Ordering::Relaxed);
    let id = AccountProfileId::new_v7(9000, [2; 10]);
    let row = AccountProfile {
        profile_id: id,
        harness: AccountHarnessKind::Codex,
        label: ProfileLabel::try_from("late".to_owned()).unwrap(),
        owner_person_id: String::from(id).parse().unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        weekly_quota_floor_bps: None,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        principal_slot_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    store.save_profile(&row).await.unwrap();
    for sql in [
        CONTAINS,
        SET_PRINCIPAL,
        SET_POLICY,
        SET_ADMIN,
        SET_FLOOR,
        UPSERT_PROJECTION,
    ] {
        let plan = plan(&store, sql).await;
        assert!(!plan.iter().any(|step| step.contains("SCAN")), "{plan:?}");
        assert!(
            plan.iter()
                .any(|step| step.contains("SEARCH account_profiles") && step.contains("id=?")),
            "{plan:?}"
        );
    }
    // The harness index finds the accounts, and each account's index its projections.
    let listed = plan(&store, LIST_PROJECTIONS).await;
    assert!(
        !listed.iter().any(|step| step.contains("SCAN")),
        "{listed:?}"
    );
    for (table, key) in [("SEARCH p ", "harness=?"), ("SEARCH x ", "profile_id=?")] {
        assert!(
            listed
                .iter()
                .any(|step| step.contains(table) && step.contains(key)),
            "{listed:?}"
        );
    }

    let projection = crate::ProfileProjection {
        id: switchboard_account_contracts::ProjectionId::new_v7(5, [6; 10]),
        profile_id: id,
        workspace_id: String::from(id).parse().unwrap(),
        report: switchboard_account_contracts::ProjectionReport {
            state: switchboard_account_contracts::ProjectionState::Failed,
            revision: 1,
            observed_digest: None,
        },
        error_code: None,
        updated_at_ms: 1,
    };
    steps();
    assert!(store.contains_profile_row(id).await.unwrap());
    let contains = steps();
    let digest = LocalPrincipalDigest::try_from("digest".to_owned()).unwrap();
    let slot = switchboard_account_contracts::PrincipalSlotId::new_v7(2, [1; 10]);
    store
        .set_principal_digest_and_slot(id, &digest, slot, 2)
        .await
        .unwrap();
    let principal = steps();
    store
        .set_profile_policy(id, Some(CreditUsagePolicy::Allow), Some(None), 3)
        .await
        .unwrap();
    let policy = steps();
    store
        .set_admin_status(id, ProfileAdminStatus::Draining, 4)
        .await
        .unwrap();
    let admin = steps();
    store.set_weekly_floor(id, None, 5).await.unwrap();
    let floor = steps();
    store.upsert_projection(&projection).await.unwrap();
    let insert = steps();
    store.upsert_projection(&projection).await.unwrap();
    let replace = steps();
    assert_eq!(
        store.list_projections(row.harness).await.unwrap(),
        [projection]
    );
    let list = steps();
    let inventory = store.account_inventory(Some(row.harness)).await.unwrap();
    assert_eq!(inventory.profiles.len(), 1);
    let one_harness = steps();
    [
        contains,
        principal,
        policy,
        admin,
        floor,
        insert,
        replace,
        list,
        one_harness,
    ]
}

#[tokio::test]
async fn targeted_statements_do_not_grow_with_other_accounts() {
    let small = targeted_work(100).await;
    let large = targeted_work(5000).await;
    eprintln!(
        "VM steps [contains,principal,policy,admin,floor,insert,replace,list,one harness]: 100 {small:?}, 5000 {large:?}"
    );
    for (a, b) in small.into_iter().zip(large) {
        assert!(a > 0 && b > 0 && b < 2 * a, "{a} -> {b}");
    }
}

/// The Router's start reads every account once: one pass, and the work of one more account is
/// the same at any size.
#[tokio::test]
async fn the_three_reads_at_the_start_pass_over_the_table_once() {
    let mut work = Vec::new();
    for count in [100_usize, 5000] {
        let (_dir, store, counter) = filled(i64::try_from(count).unwrap()).await;
        for (sql, scanned) in [
            (ALL_PROFILES, "SCAN account_profiles"),
            (ALL_ORGANIZATION, "SCAN account_profiles"),
            // One table is passed over; the other is searched for each of its rows.
            (ALL_PROJECTIONS, "SCAN x"),
        ] {
            let plan = plan(&store, sql).await;
            let scans: Vec<_> = plan.iter().filter(|step| step.contains("SCAN")).collect();
            assert!(
                matches!(scans.as_slice(), [scan] if scan.starts_with(scanned)),
                "{plan:?}"
            );
            assert_eq!(plan.len(), if sql == ALL_PROJECTIONS { 2 } else { 1 });
        }
        counter.store(0, Ordering::Relaxed);
        let mut unreadable = Vec::new();
        assert_eq!(
            store
                .read_profiles(None, &mut unreadable)
                .await
                .unwrap()
                .len(),
            count
        );
        let profiles = counter.swap(0, Ordering::Relaxed);
        assert_eq!(store.count_organization_accounts(None).await.unwrap(), 0);
        let organization = counter.swap(0, Ordering::Relaxed);
        assert_eq!(
            store
                .read_projections(None, &mut unreadable)
                .await
                .unwrap()
                .len(),
            count
        );
        let projections = counter.swap(0, Ordering::Relaxed);
        assert!(unreadable.is_empty());
        work.push((count, [profiles, organization, projections]));
    }
    eprintln!("VM steps [profiles,organization,projections]: {work:?}");
    let [(few, small), (many, large)] = work.as_slice() else {
        panic!("two sizes")
    };
    for (a, b) in small.iter().zip(large) {
        // A second pass, or a search that is a pass itself, would grow faster than the rows.
        let each = (b - a) / (many - few);
        let fixed = a - each * few;
        assert!(each > 0 && fixed < 100, "{a} -> {b}");
        assert_eq!(*b, fixed + each * many);
    }
}
