//! pq/DEL-01 Step 8 (V6, Dispositions F5 & F6) on the Tokio Central host:
//! real `NativeFleetRegistry` (`<root>/fleet_registry.sqlite`), real `<org>.sqlite`
//! stores, real `0600` KEK file loader, real `NativeMlDsa65` + `NativeSeedKeyWrap`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{SqlValue, Statement};
use collaboration_central_core::kek_ledger::{
    KEK_QUOTA_PER_GENERATION, KekLedgerError, KekLedgerPort, KekLedgerTestSupport,
};
use collaboration_central_core::org_kek_fence::{
    OrgFloorState, OrgKekFenceError, check_rotation_completion,
    create_and_commit_fenced_signing_key, create_and_commit_fenced_signing_key_with_hook,
    inspect_org_rotation_witness, install_org_commit_floor, read_org_floor_state,
    rewrap_org_signing_keys,
};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, list_revocation_log, read_validated_key_set_snapshot,
};
use collaboration_central_core::ticket_key_envelope::{
    KekId, StoredTicketKeyRow, unwrap_and_derive_signing_key,
};
use collaboration_central_tokio::{
    NativeFleetRegistry, NativeMlDsa65, NativeSeedKeyWrap, TokioWorkspaceHost,
    enumerate_tokio_org_stores, load_kek_document_from_file, open_tokio_org_store,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, SyncTime};
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use tokio::sync::oneshot;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";

#[derive(Clone)]
struct HeldClock(Arc<AtomicI64>);
impl HeldClock {
    fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }
}
impl Clock for HeldClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000001{suffix}\""))
        .expect("valid org id")
}

fn write_kek_file(dir: &Path, name: &str, json: &str) -> std::path::PathBuf {
    let secret_dir = dir.join("secrets");
    if !secret_dir.exists() {
        fs::create_dir(&secret_dir).expect("create secret dir");
    }
    fs::set_permissions(&secret_dir, Permissions::from_mode(0o700)).expect("chmod dir");
    let path = secret_dir.join(name);
    fs::write(&path, json).expect("write kek file");
    fs::set_permissions(&path, Permissions::from_mode(0o600)).expect("chmod file");
    path
}

fn phase1_kek_json() -> String {
    format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"read"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    )
}

fn phase2_kek_json() -> String {
    format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"read"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    )
}

#[tokio::test]
async fn v6_empty_store_migrations_and_separate_restore_domain() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir central");
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("01");

    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    assert_eq!(ledger.write_floor().await.expect("open ledger"), 0);
    assert_eq!(ledger.path(), root.path().join("fleet_registry.sqlite"));

    let ledger_migrations = ledger
        .storage()
        .read(Statement {
            sql: "SELECT version, description, success FROM _sqlx_migrations ORDER BY version",
            args: Vec::new(),
        })
        .await
        .expect("read ledger migrations");
    assert_eq!(ledger_migrations.rows.len(), 1);
    assert_eq!(
        ledger_migrations.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(1).expect("1")
        ))
    );

    let org_store = open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    // Automatic floor initialization on first open (no explicit sync call).
    assert_eq!(
        read_org_floor_state(&org_store).await.expect("read floor"),
        Some(OrgFloorState {
            kek_commit_floor_generation: 0,
            needs_resweep: false,
        })
    );
    let org_migrations = org_store
        .read(Statement {
            sql: "SELECT version, description, success FROM _sqlx_migrations ORDER BY version",
            args: Vec::new(),
        })
        .await
        .expect("read org migrations");
    // With test-support enabled, central_migrator appends the test probe at version 32
    // after production migrations 1..=31.
    assert!(org_migrations.rows.len() >= 31);
    let m31 = org_migrations
        .rows
        .iter()
        .find(|r| {
            r.first()
                == Some(&SqlValue::Integer(
                    central_storage::SafeInteger::new(31).expect("31"),
                ))
        })
        .expect("migration 31 applied");
    assert_eq!(
        m31.get(1),
        Some(&SqlValue::Text(
            "ticket signing keys and key lifecycle".to_owned()
        ))
    );
    assert_eq!(
        m31.get(2),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(1).expect("success=1")
        ))
    );

    // Confirm PRAGMA secure_delete = ON on the Tokio org database (Plan Decision 5).
    let secure_delete = org_store
        .read(Statement {
            sql: "PRAGMA secure_delete",
            args: Vec::new(),
        })
        .await
        .expect("read pragma secure_delete");
    assert_eq!(
        secure_delete.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(1).expect("1")
        ))
    );

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v6_paused_writer_across_floor_install_is_refused_and_spends_reservation() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir central");
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("02");

    let kek_path = write_kek_file(root.path(), "phase1.json", &phase1_kek_json());
    let keks_v1 = Arc::new(load_kek_document_from_file(&kek_path).expect("load phase1"));
    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let org_store = Arc::new(open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let initial = read_org_floor_state(org_store.as_ref())
        .await
        .expect("auto-synced floor")
        .expect("floor initialized on open");
    assert_eq!(initial.kek_commit_floor_generation, 0);

    let (paused_tx, paused_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<()>();

    let writer = {
        let org_store = org_store.clone();
        let ledger = ledger.clone();
        let keks_v1 = keks_v1.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        let org = org.clone();
        tokio::spawn(async move {
            create_and_commit_fenced_signing_key_with_hook(
                org_store.as_ref(),
                ledger.as_ref(),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks_v1.as_ref(),
                &org,
                &clock,
                ids.as_ref(),
                async move {
                    let _ = paused_tx.send(());
                    let _ = release_rx.await;
                },
            )
            .await
        })
    };

    // Wait until reservation + seal are complete and writer is paused before org commit.
    paused_rx.await.expect("writer reached pause barrier");
    assert_eq!(
        ledger.reservations_committed(1).await.expect("count gen 1"),
        1,
        "ledger reservation must be durably committed before org commit"
    );

    // Rotation installs floor 2 on ledger and on this org store while writer is paused.
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise ledger"), 2);
    let installed = install_org_commit_floor(org_store.as_ref(), 2, &clock, ids.as_ref())
        .await
        .expect("install org floor");
    assert_eq!(installed.kek_commit_floor_generation, 2);

    // Release writer -> commit fence refuses with StaleKekWriter.
    let _ = release_tx.send(());
    let outcome = writer.await.expect("writer joined");
    assert_eq!(
        outcome.unwrap_err(),
        OrgKekFenceError::StaleKekWriter {
            reservation_generation: 1,
            org_floor_generation: 2,
        }
    );

    // Org rows remain unchanged (0 rows), and reservation remains spent (1).
    let rows = org_store
        .read(Statement {
            sql: "SELECT COUNT(*) FROM ticket_signing_keys",
            args: Vec::new(),
        })
        .await
        .expect("count keys");
    assert_eq!(
        rows.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(0).expect("0")
        ))
    );
    assert_eq!(
        ledger
            .reservations_committed(1)
            .await
            .expect("reservation stays spent"),
        1
    );

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v6_commit_before_floor_install_is_found_and_rewrapped_to_same_derived_key() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir central");
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("03");

    let kek1_path = write_kek_file(root.path(), "phase1.json", &phase1_kek_json());
    let kek2_path = write_kek_file(root.path(), "phase2.json", &phase2_kek_json());
    let keks_v1 = load_kek_document_from_file(&kek1_path).expect("phase1");
    let keks_v2 = load_kek_document_from_file(&kek2_path).expect("phase2");

    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let org_store = open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );

    // Opposite order: gen-1 write commits BEFORE floor install.
    let created = create_and_commit_fenced_signing_key(
        &org_store,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("commit before floor install succeeds");
    assert_eq!(created.kek_id.as_str(), KEK_ID_1);
    assert!(
        created.log_seq >= 1,
        "F1: fenced key creation must append a TicketKeyStaged revocation-log row atomically"
    );
    let rev_log = list_revocation_log(&org_store)
        .await
        .expect("list revocation log");
    assert_eq!(rev_log.len(), 1);
    assert_eq!(rev_log[0].seq, created.log_seq);
    assert_eq!(
        rev_log[0].event,
        CentralRevocationEvent::TicketKeyStaged {
            kid: created.kid.clone(),
            public_key_b64url: URL_SAFE_NO_PAD.encode(created.derived_public_key.as_ref()),
        }
    );
    let snap = read_validated_key_set_snapshot(
        &org_store,
        None,
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org,
    )
    .await
    .expect("snapshot after fenced key creation");
    assert!(snap.cut_seq >= 1);
    assert!(snap.key_set.generation() >= 1);
    assert_eq!(snap.derived_keys.len(), 1);

    // Witness the old row before installing the barrier.
    let old_kek = KekId::parse(KEK_ID_1).expect("kek1");
    let before = inspect_org_rotation_witness(&org_store, &org, &old_kek)
        .await
        .expect("witness before");
    assert_eq!(before.old_rows, 1);

    // Phase 2 & 3: raise ledger floor -> install org barrier -> sweep/rewrap.
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise ledger"), 2);
    install_org_commit_floor(&org_store, 2, &clock, ids.as_ref())
        .await
        .expect("install org barrier");
    let receipt = rewrap_org_signing_keys(
        &org_store,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org,
        &old_kek,
        &clock,
    )
    .await
    .expect("rewrap succeeds");
    assert_eq!(receipt.rewrapped_count, 1);
    assert_eq!(receipt.old_rows_remaining, 0);
    assert_eq!(receipt.floor_installed, 2);
    assert!(!receipt.needs_resweep);
    assert_eq!(ledger.reservations_committed(2).await.expect("gen 2"), 1);

    // Read back the same row and confirm it is under KEK 2 and opens to the exact same derived public key.
    let read = org_store
        .read(Statement {
            sql: "SELECT id, organization_id, key_purpose, algorithm, public_key, wrapped_seed, kek_id FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(created.kid.clone())],
        })
        .await
        .expect("read rewrapped row");
    let row = read.rows.first().expect("row exists");
    let (
        Some(SqlValue::Text(kid)),
        Some(SqlValue::Text(row_org)),
        Some(SqlValue::Text(purpose)),
        Some(SqlValue::Text(alg)),
        Some(SqlValue::Blob(pk)),
        Some(SqlValue::Blob(wrapped)),
        Some(SqlValue::Text(kek_id)),
    ) = (
        row.first(),
        row.get(1),
        row.get(2),
        row.get(3),
        row.get(4),
        row.get(5),
        row.get(6),
    )
    else {
        panic!("unexpected row shape");
    };
    assert_eq!(kek_id, KEK_ID_2);
    let unwrapped = unwrap_and_derive_signing_key(
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org,
        &StoredTicketKeyRow {
            kid,
            organization_id: row_org,
            key_purpose: purpose,
            algorithm: alg,
            public_key: pk,
            wrapped_seed: wrapped,
            kek_id,
        },
    )
    .await
    .expect("rewrapped row opens under KEK 2");
    assert_eq!(
        unwrapped.derived_public_key(),
        created.derived_public_key.as_ref()
    );

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v6_quota_seeded_at_q_minus_1_spent_by_org_a_refuses_org_b_before_seal() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir central");
    let clock = HeldClock::new(1_861_920_000_000);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org_a = org_id("04");
    let org_b = org_id("05");

    let kek_path = write_kek_file(root.path(), "phase1.json", &phase1_kek_json());
    let keks_v1 = load_kek_document_from_file(&kek_path).expect("phase1");
    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    ledger
        .seed_reservation_count(1, KEK_QUOTA_PER_GENERATION - 1)
        .await
        .expect("seed Q-1");

    let store_a = open_tokio_org_store(
        root.path(),
        &org_a,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let store_b = open_tokio_org_store(
        root.path(),
        &org_b,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );

    // Org A spends the last slot.
    let _ = create_and_commit_fenced_signing_key(
        &store_a,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org_a,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("Org A consumes final quota slot");
    assert_eq!(
        ledger.reservations_committed(1).await.expect("readback"),
        KEK_QUOTA_PER_GENERATION
    );

    // Org B is refused before any seal.
    let err = create_and_commit_fenced_signing_key(
        &store_b,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org_b,
        &clock,
        ids.as_ref(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err,
        OrgKekFenceError::Ledger {
            error: KekLedgerError::KekQuotaExhausted { generation: 1 }
        }
    );
    assert_eq!(
        ledger
            .reservations_committed(1)
            .await
            .expect("counter persists"),
        KEK_QUOTA_PER_GENERATION
    );
    let rows_b = store_b
        .read(Statement {
            sql: "SELECT COUNT(*) FROM ticket_signing_keys",
            args: Vec::new(),
        })
        .await
        .expect("count B");
    assert_eq!(
        rows_b.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(0).expect("0")
        ))
    );

    store_a.close().await;
    store_b.close().await;
    ledger.close().await;
}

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
