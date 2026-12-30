#![cfg(test)]

mod organization_accounts;
mod released_store;

use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    HarnessAuthMethod, LocalPrincipalDigest, ObservationId, ProfileAdminStatus, ProfileLabel,
    QuotaRunRateObservation, RunRateSpan, WeeklyQuotaFloorBps,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};

fn profile() -> AccountProfile {
    let profile_id = AccountProfileId::new_v7(1, [4; 10]);
    AccountProfile {
        profile_id,
        harness: AccountHarnessKind::Codex,
        label: ProfileLabel::try_from("fixture".to_owned()).unwrap(),
        owner_person_id: String::from(AccountProfileId::new_v7(1, [3; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        principal_slot_id: None,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

#[tokio::test]
async fn private_file_persists_profile_and_observations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            path.metadata().unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }
    let mut row = profile();
    let id = row.profile_id;
    store.save_profile(&row).await.unwrap();
    row.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(10000).unwrap());
    store
        .set_weekly_floor(id, row.weekly_quota_floor_bps, 2)
        .await
        .unwrap();
    row.admin_status = ProfileAdminStatus::Draining;
    row.updated_at_ms = 3;
    store
        .set_admin_status(id, row.admin_status, 3)
        .await
        .unwrap();
    let obs = QuotaRunRateObservation {
        observed_at_ms: 3,
        reset_at_ms: 900_000,
        window_minutes: 300,
        remaining_bps: 9087,
    };
    store
        .record_run_rate_observation(ObservationId::new_v7(4, [1; 10]), id, obs, 4)
        .await
        .unwrap();
    store.close().await.unwrap();
    let store = AccountStore::open(&path).await.unwrap();
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    assert_eq!(store.list_profiles(row.harness).await.unwrap(), [row]);
    assert!(
        store
            .list_profiles(AccountHarnessKind::Claude)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.load_run_rate_span(id, 300, 900_000, 3).await.unwrap(),
        Some(RunRateSpan {
            first: obs,
            last: obs,
            has_middle: false
        })
    );
    assert!(
        store
            .load_run_rate_span(id, 300, 900_000, 2)
            .await
            .unwrap()
            .is_none()
    );
    store.set_weekly_floor(id, None, 5).await.unwrap();
    assert_eq!(
        store
            .load_profile(id)
            .await
            .unwrap()
            .unwrap()
            .weekly_quota_floor_bps,
        None
    );
}

#[tokio::test]
async fn invalid_rows_fail_closed_and_profiles_cannot_change_owners() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let mut row = profile();
    let id = row.profile_id;
    store.save_profile(&row).await.unwrap();
    row.owner_person_id = String::from(id).parse().unwrap();
    assert!(store.save_profile(&row).await.is_err());
    assert_eq!(store.load_profile(id).await.unwrap(), Some(profile()));
    row.profile_id = AccountProfileId::new_v7(2, [3; 10]);
    assert!(store.save_profile(&row).await.is_err());
    row.label = ProfileLabel::try_from("another".to_owned()).unwrap();
    store.save_profile(&row).await.unwrap();
    assert_eq!(
        store.load_profile(row.profile_id).await.unwrap().as_ref(),
        Some(&row)
    );
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    for (column, bad, good) in [
        ("admin_status", Some("invalid"), Some("enabled")),
        ("harness", Some("invalid"), Some("codex")),
        ("auth_method", Some("invalid"), Some("oauth")),
        ("auth_method", Some("OAuth"), Some("oauth")),
        ("local_principal_digest", Some(" "), None),
        ("weekly_quota_floor_bps", Some("10001"), None),
        ("weekly_quota_floor_bps", Some("-1"), None),
        ("principal_slot_id", Some("invalid"), None),
        ("label", Some(" padded "), Some("fixture")),
        (
            "owner_person_id",
            Some("invalid"),
            Some("00000000-0001-7000-8000-000000000001"),
        ),
    ] {
        let update = format!("UPDATE account_profiles SET {column}=? WHERE id=?");
        sqlx::query(sqlx::AssertSqlSafe(update.clone()))
            .bind(bad)
            .bind(String::from(id))
            .execute(&mut raw)
            .await
            .unwrap();
        assert!(store.load_profile(id).await.is_err(), "{column}");
        let readable = store
            .list_profiles(AccountHarnessKind::Codex)
            .await
            .unwrap();
        assert_eq!(readable.as_slice(), std::slice::from_ref(&row), "{column}");
        let inventory = store.account_inventory(None).await.unwrap();
        assert_eq!(inventory.unreadable_ids, [String::from(id)], "{column}");
        sqlx::query(sqlx::AssertSqlSafe(update))
            .bind(good)
            .bind(String::from(id))
            .execute(&mut raw)
            .await
            .unwrap();
        assert!(store.load_profile(id).await.unwrap().is_some());
    }
    let mut obs = QuotaRunRateObservation {
        observed_at_ms: 100,
        window_minutes: 300,
        reset_at_ms: 900_000,
        remaining_bps: 10_001,
    };
    let observation = ObservationId::new_v7(100, [9; 10]);
    assert!(
        store
            .record_run_rate_observation(observation, id, obs, 100)
            .await
            .is_err()
    );
    obs.remaining_bps = 5000;
    store
        .record_run_rate_observation(observation, id, obs, 100)
        .await
        .unwrap();
    sqlx::query("UPDATE quota_run_rate_observations SET remaining_bps=-1")
        .execute(&mut raw)
        .await
        .unwrap();
    assert!(
        store
            .load_run_rate_span(id, 300, 900_000, 100)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn auth_method_and_bound_principal_survive_reopening_and_refuse_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let mut row = profile();
    row.harness = AccountHarnessKind::Antigravity;
    store.save_profile(&row).await.unwrap();
    row.local_principal_digest = Some(LocalPrincipalDigest::try_from("first".to_owned()).unwrap());
    row.updated_at_ms = 2;
    store.save_profile(&row).await.unwrap();
    store.close().await.unwrap();

    let store = AccountStore::open(&path).await.unwrap();
    row.updated_at_ms = 3;
    store.save_profile(&row).await.unwrap();
    let mut replacement = row.clone();
    replacement.updated_at_ms = 4;
    replacement.auth_method = HarnessAuthMethod::ApiKey;
    assert!(store.save_profile(&replacement).await.is_err());
    replacement.auth_method = row.auth_method;
    replacement.local_principal_digest = None;
    assert!(store.save_profile(&replacement).await.is_err());
    replacement.local_principal_digest =
        Some(LocalPrincipalDigest::try_from("second".to_owned()).unwrap());
    assert!(store.save_profile(&replacement).await.is_err());
    assert_eq!(
        store.load_profile(row.profile_id).await.unwrap().as_ref(),
        Some(&row)
    );
    assert_eq!(store.list_profiles(row.harness).await.unwrap(), [row]);

    for (index, method) in [
        (2, HarnessAuthMethod::ApiKey),
        (3, HarnessAuthMethod::SetupToken),
    ] {
        let mut fresh = profile();
        fresh.profile_id = AccountProfileId::new_v7(index, [4; 10]);
        fresh.harness = AccountHarnessKind::Claude;
        fresh.auth_method = method;
        fresh.label = format!("fresh-{index}").try_into().unwrap();
        store.save_profile(&fresh).await.unwrap();
        assert_eq!(
            store.load_profile(fresh.profile_id).await.unwrap(),
            Some(fresh)
        );
    }
}

#[test]
fn weekly_floor_histories_persist_atomic_values() {
    use hegel::generators as gs;
    use reach_test_support::ReachTracker;
    let mut reach = ReachTracker::new(&["set", "clear", "invalid", "stale"]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = rt
        .block_on(AccountStore::open(
            &dir.path().join(HARNESS_ACCOUNTS_DATABASE),
        ))
        .unwrap();
    let row = profile();
    let id = row.profile_id;
    rt.block_on(store.save_profile(&row)).unwrap();
    let mut now = 2;
    hegel::Hegel::new(|case| {
        let floor = case.draw(gs::integers::<u16>().max_value(10000));
        let invalid = case.draw(gs::integers::<u16>().min_value(10001));
        rt.block_on(async {
            let value = Some(WeeklyQuotaFloorBps::try_from(floor).unwrap());
            store.set_weekly_floor(id, value, now).await.unwrap();
            assert_eq!(
                store
                    .load_profile(id)
                    .await
                    .unwrap()
                    .unwrap()
                    .weekly_quota_floor_bps,
                value
            );
            reach.mark("set");
            assert!(WeeklyQuotaFloorBps::try_from(invalid).is_err());
            reach.mark("invalid");
            assert!(store.set_weekly_floor(id, None, now - 1).await.is_err());
            assert_eq!(
                store
                    .load_profile(id)
                    .await
                    .unwrap()
                    .unwrap()
                    .weekly_quota_floor_bps,
                value
            );
            reach.mark("stale");
            store.set_weekly_floor(id, None, now + 1).await.unwrap();
            assert_eq!(
                store
                    .load_profile(id)
                    .await
                    .unwrap()
                    .unwrap()
                    .weekly_quota_floor_bps,
                None
            );
            reach.mark("clear");
        });
        now += 2;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("floor histories: {reach:?}");
    reach.assert_all_reached();
}

#[cfg(unix)]
#[tokio::test]
async fn existing_database_permissions_are_enforced_and_aliases_refused() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    AccountStore::open(&path)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    AccountStore::open(&path)
        .await
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(
        path.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    let alias = dir.path().join("alias");
    symlink(&path, &alias).unwrap();
    assert!(AccountStore::open(&alias).await.is_err());
    fs::hard_link(&path, dir.path().join("other")).unwrap();
    assert!(AccountStore::open(&path).await.is_err());
}

#[tokio::test]
async fn pruning_only_removes_observations_strictly_before_cutoff() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let profile = profile();
    store.save_profile(&profile).await.unwrap();
    for observed_at_ms in [2, 1, 3, 4] {
        let observation = QuotaRunRateObservation {
            observed_at_ms,
            reset_at_ms: 500,
            window_minutes: 300,
            remaining_bps: 1234,
        };
        store
            .record_run_rate_observation(
                ObservationId::new_v7(observed_at_ms.unsigned_abs(), [3; 10]),
                profile.profile_id,
                observation,
                5,
            )
            .await
            .unwrap();
    }
    assert_eq!(
        store.prune_run_rate_observations(-1, 1).await,
        Err(switchboard_account_contracts::AdapterPortError::Unavailable)
    );
    assert_eq!(
        store.prune_run_rate_observations(3, 0).await,
        Err(switchboard_account_contracts::AdapterPortError::Unavailable)
    );
    assert_eq!(store.prune_run_rate_observations(3, 1).await.unwrap(), 1);
    let page = store
        .load_run_rate_span(profile.profile_id, 300, 500, 5)
        .await
        .unwrap();
    assert_eq!(
        page.map(|s| (s.first.observed_at_ms, s.last.observed_at_ms, s.has_middle)),
        Some((2, 4, true))
    );
    assert_eq!(store.prune_run_rate_observations(3, 2).await.unwrap(), 1);
    assert_eq!(store.prune_run_rate_observations(3, 1).await.unwrap(), 0);
    let remaining = store
        .load_run_rate_span(profile.profile_id, 300, 500, 5)
        .await
        .unwrap();
    assert_eq!(
        remaining.map(|s| (s.first.observed_at_ms, s.last.observed_at_ms, s.has_middle)),
        Some((3, 4, false))
    );
}

#[tokio::test]
async fn credit_policy_default_and_invalid_tags_are_decided_on_read() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use switchboard_account_contracts::{AdapterPortError::Unavailable, CreditUsagePolicy};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let row = profile();
    let key = String::from(row.profile_id);
    sqlx::query("INSERT INTO account_profiles (id,harness,label,owner_person_id,admin_status,created_at,updated_at)
VALUES (?,'codex','fixture',?,'enabled',1,1)")
.bind(&key).bind(String::from(AccountProfileId::new_v7(1,[3;10]))).execute(&mut db).await.unwrap();
    assert_eq!(
        store
            .load_profile(row.profile_id)
            .await
            .unwrap()
            .unwrap()
            .credit_usage_policy,
        CreditUsagePolicy::Disallow
    );
    store.close().await.unwrap();
    let reopened = AccountStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .load_profile(row.profile_id)
            .await
            .unwrap()
            .as_ref(),
        Some(&row)
    );
    for bad in ["bogus", "Allow", " allow", ""] {
        sqlx::query("UPDATE account_profiles SET credit_usage_policy=? WHERE id=?")
            .bind(bad)
            .bind(&key)
            .execute(&mut db)
            .await
            .unwrap();
        assert_eq!(
            reopened.load_profile(row.profile_id).await,
            Err(Unavailable)
        );
        assert!(
            reopened
                .list_profiles(row.harness)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            reopened
                .account_inventory(Some(row.harness))
                .await
                .unwrap()
                .unreadable_ids,
            std::slice::from_ref(&key)
        );
    }
}

#[tokio::test]
async fn targeted_policy_write_checks_time_but_newer_full_save_replaces_policy() {
    use switchboard_account_contracts::{
        AdapterPortError::Unavailable,
        CreditUsagePolicy::{Allow, Disallow},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let mut row = profile();
    row.weekly_quota_floor_bps = Some(1200.try_into().unwrap());
    row.updated_at_ms = 5;
    row.credit_usage_policy = Allow;
    let id = row.profile_id;
    store.save_profile(&row).await.unwrap();
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    assert_eq!(
        store.set_credit_usage_policy(id, Disallow, 4).await,
        Err(Unavailable)
    );
    assert_eq!(
        store
            .set_credit_usage_policy(AccountProfileId::new_v7(7, [7; 10]), Disallow, 6)
            .await,
        Err(Unavailable)
    );
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    store
        .set_credit_usage_policy(id, Disallow, 5)
        .await
        .unwrap();
    row.credit_usage_policy = Disallow;
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    let mut stale = row.clone();
    store.set_credit_usage_policy(id, Allow, 6).await.unwrap();
    row.credit_usage_policy = Allow;
    row.updated_at_ms = 6;
    store.close().await.unwrap();
    let store = AccountStore::open(&path).await.unwrap();
    assert_eq!(store.load_profile(id).await.unwrap().as_ref(), Some(&row));
    stale.updated_at_ms = 7;
    store.save_profile(&stale).await.unwrap();
    assert_eq!(store.load_profile(id).await.unwrap(), Some(stale));
}

#[tokio::test]
async fn independent_policy_principal_and_workspace_writes_survive_reopen() {
    use switchboard_account_contracts::{
        CreditUsagePolicy, PrincipalSlotId, ProjectionId, ProjectionReport, ProjectionState,
    };
    use switchboard_account_store::ProfileProjection;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let p = profile();
    let id = p.profile_id;
    store.save_profile(&p).await.unwrap();
    let floor = WeeklyQuotaFloorBps::try_from(123).unwrap();
    store
        .set_profile_policy(id, Some(CreditUsagePolicy::Allow), Some(Some(floor)), 2)
        .await
        .unwrap();
    let digest = LocalPrincipalDigest::try_from("confirmed".to_owned()).unwrap();
    let slot = PrincipalSlotId::new_v7(1, [3; 10]);
    store
        .set_principal_digest_and_slot(id, &digest, slot, 3)
        .await
        .unwrap();
    store.set_profile_policy(id, None, None, 4).await.unwrap();
    let mut saved = store.load_profile(id).await.unwrap().unwrap();
    assert_eq!(saved.weekly_quota_floor_bps, Some(floor));
    assert_eq!(saved.credit_usage_policy, CreditUsagePolicy::Allow);
    assert_eq!(saved.principal_slot_id, Some(slot));
    assert_eq!(saved.local_principal_digest, Some(digest));
    store
        .set_profile_policy(id, None, Some(None), 5)
        .await
        .unwrap();
    for (n, revision) in [(1, 1), (2, 1), (1, 2)] {
        store
            .upsert_projection(&ProfileProjection {
                id: ProjectionId::new_v7(revision, [n; 10]),
                profile_id: id,
                workspace_id: String::from(AccountProfileId::new_v7(1, [n; 10]))
                    .parse()
                    .unwrap(),
                report: ProjectionReport {
                    state: ProjectionState::Projected,
                    revision,
                    observed_digest: Some("a".repeat(128)),
                },
                error_code: None,
                updated_at_ms: 5,
            })
            .await
            .unwrap();
    }
    store.close().await.unwrap();
    let store = AccountStore::open(&path).await.unwrap();
    assert_eq!(
        store
            .load_profile(id)
            .await
            .unwrap()
            .unwrap()
            .weekly_quota_floor_bps,
        None
    );
    let rows = store.list_projections(p.harness).await.unwrap();
    saved.weekly_quota_floor_bps = None;
    saved.updated_at_ms = 5;
    assert_eq!(store.list_profiles(p.harness).await.unwrap(), [saved]);
    for (row, seed) in rows.iter().zip([1, 2]) {
        assert_eq!(row.profile_id, id);
        assert_eq!(
            row.workspace_id.as_str(),
            String::from(AccountProfileId::new_v7(1, [seed; 10]))
        );
        assert_eq!(row.report.state, ProjectionState::Projected);
        assert_eq!(row.report.observed_digest, Some("a".repeat(128)));
    }
    assert_eq!(
        rows.iter().map(|r| r.report.revision).collect::<Vec<_>>(),
        [2, 1]
    );
    assert!(
        store
            .list_projections(AccountHarnessKind::Claude)
            .await
            .unwrap()
            .is_empty()
    );
    store.close().await.unwrap();
}
