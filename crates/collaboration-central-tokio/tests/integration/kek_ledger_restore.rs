use super::*;

#[tokio::test]
async fn v6_restored_org_store_fences_on_open_and_completion_covers_cold_empty_new_restored() {
    let root = TempDir::new().expect("tempdir");
    let central_dir = root.path().join("central");
    fs::create_dir_all(&central_dir).expect("mkdir central");
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());

    let org_restored = org_id("10");
    let org_cold = org_id("11");
    let org_empty = org_id("12");
    let org_new = org_id("13");

    let kek1_path = write_kek_file(root.path(), "phase1.json", &phase1_kek_json());
    let kek2_path = write_kek_file(root.path(), "phase2.json", &phase2_kek_json());
    let keks_v1 = load_kek_document_from_file(&kek1_path).expect("phase1");
    let keks_v2 = load_kek_document_from_file(&kek2_path).expect("phase2");
    let old_kek = KekId::parse(KEK_ID_1).expect("kek1");

    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));

    // Populate org_restored at current schema with floor 0 and a KEK-1 key, then snapshot its file.
    let backup_path = root.path().join("org_restored_backup.sqlite");
    {
        let store_a = open_tokio_org_store(
            root.path(),
            &org_restored,
            ledger.clone(),
            clock_arc.clone(),
            ids.clone(),
        );
        let _ = create_and_commit_fenced_signing_key(
            &store_a,
            ledger.as_ref(),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks_v1,
            &org_restored,
            &clock,
            ids.as_ref(),
        )
        .await
        .expect("seed KEK-1 key");
        // Checkpoint WAL into main DB file before closing and taking backup copy.
        let _ = store_a
            .read(Statement {
                sql: "PRAGMA wal_checkpoint(TRUNCATE)",
                args: Vec::new(),
            })
            .await
            .expect("checkpoint");
        store_a.close().await;
    }
    let org_restored_db = central_dir.join(format!("{}.sqlite", org_restored.as_str()));
    fs::copy(&org_restored_db, &backup_path).expect("backup org store");

    // Cold store & empty store opened at floor 0 before rotation.
    let store_cold = open_tokio_org_store(
        root.path(),
        &org_cold,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    assert_eq!(
        read_org_floor_state(&store_cold).await.expect("open cold"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 0,
            needs_resweep: false,
        })
    );
    let store_empty = open_tokio_org_store(
        root.path(),
        &org_empty,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    assert_eq!(
        read_org_floor_state(&store_empty)
            .await
            .expect("open empty"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 0,
            needs_resweep: false,
        })
    );

    // Rotate globally to generation 2.
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise ledger"), 2);
    install_org_commit_floor(&store_cold, 2, &clock, ids.as_ref())
        .await
        .expect("barrier cold");
    install_org_commit_floor(&store_empty, 2, &clock, ids.as_ref())
        .await
        .expect("barrier empty");

    // Newly created store initializes floor AUTOMATICALLY from ledger on first open
    // (ZERO explicit sync call, ZERO seal -> floor 2, needs_resweep = false).
    let store_new = open_tokio_org_store(
        root.path(),
        &org_new,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let new_floor = read_org_floor_state(&store_new)
        .await
        .expect("read new floor")
        .expect("auto-initialized on creation");
    assert_eq!(new_floor.kek_commit_floor_generation, 2);
    assert!(!new_floor.needs_resweep);

    // Restore org_restored from backup (lower floor 0 + KEK-1 row) while ledger remains at floor 2.
    for ext in ["sqlite-wal", "sqlite-shm"] {
        let sidecar = central_dir.join(format!("{}.{ext}", org_restored.as_str()));
        let _ = fs::remove_file(sidecar);
    }
    fs::copy(&backup_path, &org_restored_db).expect("restore backup");

    // On first open after restore: floor is AUTOMATICALLY raised to 2 and needs_resweep = true
    // BEFORE any explicit sync helper or seal executes!
    let store_restored = open_tokio_org_store(
        root.path(),
        &org_restored,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let synced = read_org_floor_state(&store_restored)
        .await
        .expect("first read after restore")
        .expect("auto-synced on reopen");
    assert_eq!(synced.kek_commit_floor_generation, 2);
    assert!(synced.needs_resweep);

    // A stale gen-1 writer cannot seal into the restored store (still zero manual sync call).
    assert!(matches!(
        create_and_commit_fenced_signing_key(
            &store_restored,
            ledger.as_ref(),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks_v1,
            &org_restored,
            &clock,
            ids.as_ref(),
        )
        .await,
        Err(OrgKekFenceError::Ledger {
            error: KekLedgerError::StaleKekWriter {
                write_generation: 1,
                write_floor_generation: 2,
            }
        })
    ));

    // Inventory completion check across all 4 stores (cold, empty, new, restored) fails before resweep.
    let inventory = enumerate_tokio_org_stores(root.path()).expect("enumerate inventory");
    assert_eq!(inventory.len(), 4);
    let mut witnesses_before = Vec::new();
    for (org, _) in &inventory {
        let s = match org {
            o if o == &org_restored => &store_restored,
            o if o == &org_cold => &store_cold,
            o if o == &org_empty => &store_empty,
            _ => &store_new,
        };
        witnesses_before.push(
            inspect_org_rotation_witness(s, org, &old_kek)
                .await
                .expect("witness"),
        );
    }
    let before_report = check_rotation_completion(
        ledger.write_floor().await.expect("floor"),
        2,
        &witnesses_before,
    );
    assert!(!before_report.complete);
    assert_eq!(
        before_report.incomplete_organizations,
        vec![org_restored.clone()]
    );

    // Re-sweep the restored store -> moves KEK-1 row to KEK-2 and clears needs_resweep.
    let rewrap = rewrap_org_signing_keys(
        &store_restored,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org_restored,
        &old_kek,
        &clock,
    )
    .await
    .expect("resweep restored store");
    assert_eq!(rewrap.rewrapped_count, 1);
    assert_eq!(rewrap.old_rows_remaining, 0);
    assert!(!rewrap.needs_resweep);

    // Completion check across all 4 stores now passes.
    let mut witnesses_after = Vec::new();
    for (org, _) in &inventory {
        let s = match org {
            o if o == &org_restored => &store_restored,
            o if o == &org_cold => &store_cold,
            o if o == &org_empty => &store_empty,
            _ => &store_new,
        };
        witnesses_after.push(
            inspect_org_rotation_witness(s, org, &old_kek)
                .await
                .expect("witness"),
        );
    }
    let after_report = check_rotation_completion(
        ledger.write_floor().await.expect("floor"),
        2,
        &witnesses_after,
    );
    assert!(after_report.complete);
    assert!(after_report.incomplete_organizations.is_empty());

    store_restored.close().await;
    store_cold.close().await;
    store_empty.close().await;
    store_new.close().await;

    // Also prove automatic floor establishment on creation AND restored reopen through
    // the real TokioWorkspaceHost::open + TokioWorkspaceHost::central() owning entry!
    let org_host_new = org_id("14");
    let org_host_restored = org_id("15");
    let host_restored_db = central_dir.join(format!("{}.sqlite", org_host_restored.as_str()));
    fs::copy(&backup_path, &host_restored_db).expect("seed restored org for TokioWorkspaceHost");
    let manual_clock = Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::from_timestamp_millis(1_861_920_000_000).expect("valid ts"),
    ));
    let host = TokioWorkspaceHost::open(root.path(), manual_clock)
        .await
        .expect("open TokioWorkspaceHost");
    let host_new_runtime = host
        .central(&org_host_new)
        .await
        .expect("open brand-new org via TokioWorkspaceHost::central");
    assert_eq!(
        read_org_floor_state(host_new_runtime.runtime().statement_host())
            .await
            .expect("read floor via host"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 2,
            needs_resweep: false,
        })
    );
    let host_restored_runtime = host
        .central(&org_host_restored)
        .await
        .expect("reopen restored org via TokioWorkspaceHost::central");
    assert_eq!(
        read_org_floor_state(host_restored_runtime.runtime().statement_host())
            .await
            .expect("read restored floor via host"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 2,
            needs_resweep: true,
        })
    );
    host.close().await;
    ledger.close().await;
}
