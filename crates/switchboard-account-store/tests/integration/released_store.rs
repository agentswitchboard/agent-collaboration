use super::*;
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use switchboard_account_contracts::{
    AdapterPortError::Unavailable, CreditUsagePolicy, PrincipalSlotId, ProjectionId,
    ProjectionReport, ProjectionState,
};
use switchboard_account_store::ProfileProjection;

#[tokio::test]
async fn released_account_stores_keep_profiles_history_and_unreadable_records() {
    let starts = [
        (202612220001_i64, 1_i64), // 0.1.253
        (202612230001, 2),         // 0.1.254
        (202612230002, 3),         // 0.1.255 and 0.1.256
    ];
    for (last, versions) in starts {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .foreign_keys(true);
        let mut db = SqliteConnection::connect_with(&options).await.unwrap();
        let shipped = Migrator::with_migrations(
            sqlx::migrate!("./migrations")
                .iter()
                .filter(|m| m.version <= last)
                .cloned()
                .collect(),
        );
        shipped.run_direct(None, &mut db, false).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM _sqlx_migrations WHERE success=1")
                .fetch_one(&mut db)
                .await
                .unwrap(),
            versions
        );

        let mut bound = profile();
        let slot = PrincipalSlotId::new_v7(2, [1; 10]);
        bound.principal_slot_id = Some(slot);
        bound.local_principal_digest =
            Some(LocalPrincipalDigest::try_from("bound".to_owned()).unwrap());
        bound.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(425).unwrap());
        bound.admin_status = ProfileAdminStatus::Draining;
        bound.updated_at_ms = 2;
        let mut plain = profile();
        plain.profile_id = AccountProfileId::new_v7(2, [2; 10]);
        plain.label = "plain".to_owned().try_into().unwrap();
        let damaged = AccountProfileId::new_v7(2, [3; 10]);
        let organization = AccountProfileId::new_v7(2, [4; 10]);
        let workspace = String::from(AccountProfileId::new_v7(2, [5; 10]));
        // Releases without the column get the default at the upgrade.
        let stores_credit_policy = last >= 202612230002;
        if stores_credit_policy {
            bound.credit_usage_policy = CreditUsagePolicy::Allow;
        }
        let owner = bound.owner_person_id.as_str();
        sqlx::query("INSERT INTO account_profiles
            (id,harness,label,home_kind,credential_class,owner_person_id,organization_id,workspace_id,
             admin_status,weekly_quota_floor_bps,principal_slot_id,local_principal_digest,created_at,updated_at)
            VALUES
            (?,'codex','fixture','managed_isolated','personal',?,NULL,NULL,'draining',425,?,'bound',1,2),
            (?,'codex','plain','managed_isolated','personal',?,NULL,NULL,'enabled',NULL,NULL,NULL,1,1),
            (?,'codex','unreadable','managed_isolated','personal',?,NULL,NULL,'bad',NULL,NULL,NULL,1,1),
            (?,'codex','organization','managed_isolated','org_commercial',NULL,'team',?,'enabled',NULL,NULL,NULL,1,1)")
            .bind(String::from(bound.profile_id)).bind(owner).bind(String::from(slot))
            .bind(String::from(plain.profile_id)).bind(owner)
            .bind(String::from(damaged)).bind(owner)
            .bind(String::from(organization)).bind(&workspace)
            .execute(&mut db).await.unwrap();
        if stores_credit_policy {
            for (id, policy) in [(bound.profile_id, "allow"), (plain.profile_id, "disallow")] {
                let stored =
                    sqlx::query("UPDATE account_profiles SET credit_usage_policy=? WHERE id=?")
                        .bind(policy)
                        .bind(String::from(id))
                        .execute(&mut db)
                        .await
                        .unwrap();
                assert_eq!(stored.rows_affected(), 1);
            }
        }

        let mut history = Vec::new();
        for (at, remaining) in [(3_i64, 8000_u32), (4, 6300)] {
            sqlx::query("INSERT INTO quota_run_rate_observations
                (id,profile_id,window_minutes,reset_at_ms,remaining_bps,observed_at_ms,created_at,updated_at)
                VALUES (?,?,300,900000,?,?,?,?)")
                .bind(String::from(ObservationId::new_v7(at.unsigned_abs(), [7;10])))
                .bind(String::from(bound.profile_id)).bind(i64::from(remaining))
                .bind(at).bind(at).bind(at).execute(&mut db).await.unwrap();
            history.push(QuotaRunRateObservation {
                observed_at_ms: at,
                window_minutes: 300,
                reset_at_ms: 900000,
                remaining_bps: remaining,
            });
        }
        db.close().await.unwrap();

        let projection = ProfileProjection {
            id: ProjectionId::new_v7(5, [6; 10]),
            profile_id: bound.profile_id,
            workspace_id: workspace.parse().unwrap(),
            report: ProjectionReport {
                state: ProjectionState::Projected,
                revision: 1,
                observed_digest: Some("a".repeat(128)),
            },
            error_code: None,
            updated_at_ms: 5,
        };
        for first_open in [true, false] {
            let store = AccountStore::open(&path).await.unwrap();
            let harness = AccountHarnessKind::Codex;
            assert_eq!(
                store.list_profiles(harness).await.unwrap(),
                [bound.clone(), plain.clone()]
            );
            for expected in [&bound, &plain] {
                assert_eq!(
                    store
                        .load_profile(expected.profile_id)
                        .await
                        .unwrap()
                        .as_ref(),
                    Some(expected)
                );
            }
            assert_eq!(
                store
                    .load_run_rate_span(bound.profile_id, 300, 900_000, 4)
                    .await
                    .unwrap(),
                Some(RunRateSpan {
                    first: history[0],
                    last: history[1],
                    has_middle: false
                })
            );
            assert!(
                store
                    .load_run_rate_span(plain.profile_id, 300, 900_000, 4)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                store
                    .count_organization_accounts(Some(harness))
                    .await
                    .unwrap(),
                1
            );
            // Startup cleanup cannot infer absence from visibility or a failed decode.
            assert!(store.contains_profile_row(organization).await.unwrap());
            assert!(store.contains_profile_row(damaged).await.unwrap());
            assert!(
                !store
                    .contains_profile_row(AccountProfileId::new_v7(9, [8; 10]))
                    .await
                    .unwrap()
            );
            assert_eq!(store.load_profile(organization).await.unwrap(), None);
            assert_eq!(store.load_profile(damaged).await, Err(Unavailable));
            assert_eq!(
                store
                    .account_inventory(Some(harness))
                    .await
                    .unwrap()
                    .unreadable_ids,
                [String::from(damaged)]
            );
            if first_open {
                store.upsert_projection(&projection).await.unwrap();
            }
            assert_eq!(
                store.list_projections(harness).await.unwrap().as_slice(),
                std::slice::from_ref(&projection)
            );
            if !first_open {
                // Only the next successful measurement can retire the shipped history.
                let now = 9 * 86_400_000;
                let fresh = QuotaRunRateObservation {
                    observed_at_ms: now,
                    reset_at_ms: now + 900_000,
                    ..history[1]
                };
                store
                    .record_run_rate_observation(
                        ObservationId::new_v7(now.unsigned_abs(), [7; 10]),
                        bound.profile_id,
                        fresh,
                        now,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    store
                        .load_run_rate_span(bound.profile_id, 300, 900_000, 4)
                        .await
                        .unwrap(),
                    None
                );
                assert_eq!(
                    store
                        .load_run_rate_span(bound.profile_id, 300, fresh.reset_at_ms, now)
                        .await
                        .unwrap()
                        .unwrap()
                        .last,
                    fresh
                );
            }
            store.close().await.unwrap();
        }
        let mut raw = SqliteConnection::connect_with(&options).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM account_profiles
            WHERE id=? AND owner_person_id IS NULL AND organization_id='team' AND workspace_id=?
              AND harness='codex' AND label='organization' AND admin_status='enabled'
              AND weekly_quota_floor_bps IS NULL AND principal_slot_id IS NULL
              AND local_principal_digest IS NULL AND principal_display IS NULL AND created_at=1 AND updated_at=1")
            .bind(String::from(organization)).bind(&workspace).fetch_one(&mut raw).await.unwrap(), 1);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT admin_status FROM account_profiles WHERE id=?")
                .bind(String::from(damaged))
                .fetch_one(&mut raw)
                .await
                .unwrap(),
            "bad"
        );
    }
}

#[tokio::test]
async fn damaged_projection_is_isolated_and_query_failures_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let p = profile();
    store.save_profile(&p).await.unwrap();
    let mut expected = Vec::new();
    for seed in [1, 2, 3] {
        let projection = ProfileProjection {
            id: ProjectionId::new_v7(3, [seed; 10]),
            profile_id: p.profile_id,
            workspace_id: String::from(AccountProfileId::new_v7(4, [seed; 10]))
                .parse()
                .unwrap(),
            report: ProjectionReport {
                state: ProjectionState::Projected,
                revision: 2,
                observed_digest: Some("c".repeat(128)),
            },
            error_code: None,
            updated_at_ms: 5,
        };
        store.upsert_projection(&projection).await.unwrap();
        if seed != 2 {
            expected.push(projection);
        }
    }
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let bad = String::from(ProjectionId::new_v7(3, [2; 10]));
    sqlx::query("UPDATE profile_extension_projections SET state='bad' WHERE id=?")
        .bind(&bad)
        .execute(&mut raw)
        .await
        .unwrap();
    assert_eq!(store.list_projections(p.harness).await.unwrap(), expected);
    assert_eq!(
        store.account_inventory(None).await.unwrap().unreadable_ids,
        std::slice::from_ref(&bad)
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM profile_extension_projections WHERE id=?"
        )
        .bind(&bad)
        .fetch_one(&mut raw)
        .await
        .unwrap(),
        "bad"
    );

    sqlx::query("ALTER TABLE account_profiles RENAME TO unavailable_profiles")
        .execute(&mut raw)
        .await
        .unwrap();
    assert_eq!(store.list_profiles(p.harness).await, Err(Unavailable));
    assert_eq!(store.list_projections(p.harness).await, Err(Unavailable));
}
