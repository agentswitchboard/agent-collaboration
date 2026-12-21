use super::*;

#[tokio::test]
async fn v6_workerd_restored_store_fences_on_open_and_completion_covers_cold_empty_new_restored() {
    use std::os::unix::fs::PermissionsExt as _;

    let persistence = tempfile::TempDir::new().expect("persistence tempdir");
    std::fs::set_permissions(persistence.path(), std::fs::Permissions::from_mode(0o700))
        .expect("chmod 0700 persistence dir");
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));

    let org_restored = org_id("10");
    let org_cold = org_id("11");
    let org_empty = org_id("12");
    let org_new = org_id("13");

    // Phase 1 host: seed org_restored (floor 0 + KEK-1 row), org_empty (floor 0),
    // raise ledger to floor 2, verify brand-new org_new auto-syncs on first read-floor
    // without any explicit sync call, then persist restored floor 0 on org_restored and close!
    {
        let host = WorkerdHost::open_with_persistence(clock.clone(), persistence.path())
            .await
            .unwrap();
        let origin = host.public_origin();

        let _: bool = post_ledger(
            origin,
            "set-clock",
            &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
        )
        .await;
        for org in [&org_restored, &org_cold, &org_empty] {
            let _: bool = post_org(
                origin,
                org,
                "set-clock",
                &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
            )
            .await;
        }

        // Seed org_restored at floor 0 with a KEK-1 key.
        let _: bool = post_org(
            origin,
            &org_restored,
            "set-kek-doc",
            &serde_json::json!({ "kekDocJson": phase1_kek_json() }),
        )
        .await;
        let _: Result<CreatedKeyResponse, OrgKekFenceError> =
            post_org(origin, &org_restored, "create-fenced-key", &()).await;

        // Empty store already auto-initialized at floor 0.
        let empty_floor: Result<Option<OrgFloorState>, OrgKekFenceError> =
            post_org(origin, &org_empty, "read-floor", &()).await;
        assert_eq!(
            empty_floor.expect("empty floor"),
            Some(OrgFloorState {
                kek_commit_floor_generation: 0,
                needs_resweep: false,
            })
        );

        // Raise ledger floor to 2 and install barrier on cold & empty stores.
        let _: Result<u32, KekLedgerError> = post_ledger(
            origin,
            "raise-write-floor",
            &serde_json::json!({ "generation": 2 }),
        )
        .await;
        let _: Result<OrgFloorState, OrgKekFenceError> = post_org(
            origin,
            &org_cold,
            "install-floor",
            &serde_json::json!({ "targetGeneration": 2 }),
        )
        .await;
        let _: Result<OrgFloorState, OrgKekFenceError> = post_org(
            origin,
            &org_empty,
            "install-floor",
            &serde_json::json!({ "targetGeneration": 2 }),
        )
        .await;

        // Cold creation proof (F6): FIRST request to brand-new org_new is read-floor
        // (ZERO explicit sync-floor call, ZERO seal) -> MUST observe floor 2, needs_resweep = false!
        let new_floor: Result<Option<OrgFloorState>, OrgKekFenceError> =
            post_org(origin, &org_new, "read-floor", &()).await;
        assert_eq!(
            new_floor.expect("new store auto-initialized on first open"),
            Some(OrgFloorState {
                kek_commit_floor_generation: 2,
                needs_resweep: false,
            })
        );

        // Persist org_restored at floor 0 with its KEK-1 row while KekLedgerObject stays at floor 2.
        let _: serde_json::Value = post_org(
            origin,
            &org_restored,
            "simulate-restore-floor",
            &serde_json::json!({ "floorGeneration": 0 }),
        )
        .await;
        host.close().await;
    }

    // Phase 2 host: REAL workerd restart on the same private persistence directory!
    // FIRST request to org_restored is read-floor (ZERO explicit sync-floor call):
    // CentralObject MUST automatically sync from KEK_LEDGER on reopen -> floor 2, needs_resweep = true!
    let host2 = WorkerdHost::open_with_persistence(clock, persistence.path())
        .await
        .unwrap();
    let origin2 = host2.public_origin();

    let reopened_floor: Result<Option<OrgFloorState>, OrgKekFenceError> =
        post_org(origin2, &org_restored, "read-floor", &()).await;
    assert_eq!(
        reopened_floor.expect("reopened restored store auto-synced on open"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 2,
            needs_resweep: true,
        })
    );

    // Stale gen-1 seal is immediately refused on reopen without any manual sync helper.
    let _: bool = post_org(
        origin2,
        &org_restored,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase1_kek_json() }),
    )
    .await;
    let stale: Result<CreatedKeyResponse, OrgKekFenceError> =
        post_org(origin2, &org_restored, "create-fenced-key", &()).await;
    assert!(matches!(
        stale,
        Err(OrgKekFenceError::Ledger {
            error: KekLedgerError::StaleKekWriter {
                write_generation: 1,
                write_floor_generation: 2,
            }
        })
    ));

    // Completion check across all 4 stores (cold, empty, new, restored) fails before resweep.
    let mut before_witnesses = Vec::new();
    for org in [&org_restored, &org_cold, &org_empty, &org_new] {
        let w: Result<OrgStoreRotationWitness, OrgKekFenceError> = post_org(
            origin2,
            org,
            "witness",
            &serde_json::json!({ "oldKekId": KEK_ID_1 }),
        )
        .await;
        before_witnesses.push(w.expect("witness"));
    }
    let before_report = check_rotation_completion(2, 2, &before_witnesses);
    assert!(!before_report.complete);
    assert_eq!(
        before_report.incomplete_organizations,
        vec![org_restored.clone()]
    );

    // Re-sweep restored store under KEK 2.
    let _: bool = post_org(
        origin2,
        &org_restored,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase2_kek_json() }),
    )
    .await;
    let rewrap: Result<OrgRewrapReceipt, OrgKekFenceError> = post_org(
        origin2,
        &org_restored,
        "rewrap-keys",
        &serde_json::json!({ "oldKekId": KEK_ID_1 }),
    )
    .await;
    let rewrap = rewrap.expect("rewrap restored");
    assert_eq!(rewrap.rewrapped_count, 1);
    assert_eq!(rewrap.old_rows_remaining, 0);
    assert!(!rewrap.needs_resweep);

    // Completion check across all 4 stores now succeeds.
    let mut after_witnesses = Vec::new();
    for org in [&org_restored, &org_cold, &org_empty, &org_new] {
        let w: Result<OrgStoreRotationWitness, OrgKekFenceError> = post_org(
            origin2,
            org,
            "witness",
            &serde_json::json!({ "oldKekId": KEK_ID_1 }),
        )
        .await;
        after_witnesses.push(w.expect("witness"));
    }
    let after_report = check_rotation_completion(2, 2, &after_witnesses);
    assert!(after_report.complete);
    assert!(after_report.incomplete_organizations.is_empty());

    host2.close().await;
}
