//! pq/DEL-01 Step 8 (V6, Dispositions F5 & F6) on real local `workerd`:
//! real `FleetRegistryObject` (`FLEET_REGISTRY/global`), real `CentralObject` SQLite DOs,
//! real `WorkerMlDsa65` + `WorkerSeedKeyWrap` WebCrypto adapters.

use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{ReadOutcome, SqlValue, StoreFailure};
use collaboration_central_core::kek_ledger::{KEK_QUOTA_PER_GENERATION, KekLedgerError};
use collaboration_central_core::org_kek_fence::{
    OrgFloorState, OrgKekFenceError, OrgRewrapReceipt, OrgStoreRotationWitness,
    check_rotation_completion,
};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, CentralRevocationLogEntry, TicketKeyCustodyError,
};
use collaboration_central_core::ticket_key_envelope::EnvelopeCustodyError;
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicI64};

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
const BASE_TIME_MS: i64 = 1_861_920_000_000;

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000002{suffix}\""))
        .expect("valid org id")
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedKeyResponse {
    kid: String,
    kek_id: String,
    #[expect(dead_code, reason = "asserted when needed across wire shapes")]
    kek_generation: u32,
    #[expect(dead_code, reason = "present on the wire receipt")]
    reservation_id: String,
    derived_public_key_bytes: Vec<u8>,
    log_seq: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotResponseJson {
    cut_seq: i64,
    key_set_generation: u64,
    keys: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeySummaryRow {
    kid: String,
    kek_id: Option<String>,
    #[expect(dead_code, reason = "present on the wire summary")]
    lifecycle: String,
    #[expect(dead_code, reason = "present on the wire summary")]
    lifecycle_generation: i64,
}

async fn post_ledger<T: DeserializeOwned>(origin: &str, op: &str, body: &impl Serialize) -> T {
    let response = workerd_control_http_client()
        .post(format!("{origin}/test-support/ticket-custody/ledger/{op}"))
        .json(body)
        .send()
        .await
        .expect("ledger request sent");
    assert_eq!(
        response.status(),
        200,
        "ledger {op} failed with HTTP {}",
        response.status()
    );
    response.json().await.expect("ledger response json")
}

async fn post_org<T: DeserializeOwned>(
    origin: &str,
    org: &OrganizationId,
    op: &str,
    body: &impl Serialize,
) -> T {
    let response = workerd_control_http_client()
        .post(format!(
            "{origin}/test-support/ticket-custody/org/{}/{op}",
            org.as_str()
        ))
        .json(body)
        .send()
        .await
        .expect("org custody request sent");
    assert_eq!(
        response.status(),
        200,
        "org {op} failed with HTTP {}",
        response.status()
    );
    response.json().await.expect("org custody response json")
}

#[tokio::test]
async fn v6_workerd_empty_store_migrations_and_separate_restore_domain() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin();
    let org = org_id("01");

    let _: bool = post_ledger(
        origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;

    let ledger_floor: Result<u32, KekLedgerError> = post_ledger(origin, "write-floor", &()).await;
    assert_eq!(ledger_floor.expect("ledger opens empty"), 0);

    let ledger_migrations: Result<ReadOutcome, StoreFailure> =
        post_ledger(origin, "migrations", &()).await;
    let ledger_migrations = ledger_migrations.expect("ledger migration history");
    assert_eq!(ledger_migrations.rows.len(), 1);
    assert_eq!(
        ledger_migrations.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(1).expect("1")
        ))
    );

    let org_migrations: Result<ReadOutcome, StoreFailure> =
        post_org(origin, &org, "migrations", &()).await;
    let org_migrations = org_migrations.expect("org migration history");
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

    host.close().await;
}

#[tokio::test]
async fn v6_workerd_paused_writer_across_floor_install_refused_and_spends_reservation() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();
    let org = org_id("02");

    let _: bool = post_ledger(
        &origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        &origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        &origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase1_kek_json() }),
    )
    .await;
    let floor: Result<OrgFloorState, OrgKekFenceError> =
        post_org(&origin, &org, "sync-floor", &()).await;
    assert_eq!(floor.expect("initial floor").kek_commit_floor_generation, 0);

    // Arm pause between committed KekLedger reservation+seal and org commit.
    let _: bool = post_org(&origin, &org, "arm-commit-pause", &()).await;

    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let writer = tokio::spawn(async move {
        post_org::<Result<CreatedKeyResponse, OrgKekFenceError>>(
            &origin_bg,
            &org_bg,
            "create-fenced-key",
            &(),
        )
        .await
    });

    // Wait until writer has committed its KekLedger reservation and paused before org commit.
    let _: bool = post_org(&origin, &org, "wait-commit-paused", &()).await;

    // Independently observe committed reservation on FleetRegistryObject.
    let count: Result<u64, KekLedgerError> = post_ledger(
        &origin,
        "reservations-committed",
        &serde_json::json!({ "generation": 1 }),
    )
    .await;
    assert_eq!(count.expect("count gen 1"), 1);

    // Raise ledger write floor to 2 and install org commit floor 2 while writer is paused.
    let raised: Result<u32, KekLedgerError> = post_ledger(
        &origin,
        "raise-write-floor",
        &serde_json::json!({ "generation": 2 }),
    )
    .await;
    assert_eq!(raised.expect("raised"), 2);
    let installed: Result<OrgFloorState, OrgKekFenceError> = post_org(
        &origin,
        &org,
        "install-floor",
        &serde_json::json!({ "targetGeneration": 2 }),
    )
    .await;
    assert_eq!(installed.expect("installed").kek_commit_floor_generation, 2);

    // Release paused writer -> refused with StaleKekWriter.
    let released: bool = post_org(&origin, &org, "release-commit-pause", &()).await;
    assert!(released);
    let result = writer.await.expect("writer task joined");
    assert_eq!(
        result.unwrap_err(),
        OrgKekFenceError::StaleKekWriter {
            reservation_generation: 1,
            org_floor_generation: 2,
        }
    );

    // Org rows remain unchanged (0 rows) and ledger reservation stays spent (1).
    let keys: Vec<KeySummaryRow> = post_org(&origin, &org, "list-keys", &()).await;
    assert!(keys.is_empty());
    let count_after: Result<u64, KekLedgerError> = post_ledger(
        &origin,
        "reservations-committed",
        &serde_json::json!({ "generation": 1 }),
    )
    .await;
    assert_eq!(count_after.expect("reservation still spent"), 1);

    host.close().await;
}

#[tokio::test]
async fn v6_workerd_commit_before_floor_install_then_rewrap_preserves_derived_key() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin();
    let org = org_id("03");

    let _: bool = post_ledger(
        origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase1_kek_json() }),
    )
    .await;
    let _: Result<OrgFloorState, OrgKekFenceError> =
        post_org(origin, &org, "sync-floor", &()).await;

    // Commit gen-1 key BEFORE floor install.
    let created: Result<CreatedKeyResponse, OrgKekFenceError> =
        post_org(origin, &org, "create-fenced-key", &()).await;
    let created = created.expect("commit before floor install succeeds");
    assert_eq!(created.kek_id, KEK_ID_1);
    assert!(
        created.log_seq >= 1,
        "F1: workerd fenced key creation must append a TicketKeyStaged revocation-log row atomically"
    );
    let rev_log: Result<Vec<CentralRevocationLogEntry>, StoreFailure> =
        post_org(origin, &org, "list-revocation-log", &()).await;
    let rev_log = rev_log.expect("list revocation log");
    assert_eq!(rev_log.len(), 1);
    assert_eq!(rev_log[0].seq, created.log_seq);
    assert_eq!(
        rev_log[0].event,
        CentralRevocationEvent::TicketKeyStaged {
            kid: created.kid.clone(),
            public_key_b64url: URL_SAFE_NO_PAD.encode(&created.derived_public_key_bytes),
        }
    );
    let snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;
    let snap = snap.expect("snapshot after workerd fenced key creation");
    assert!(snap.cut_seq >= 1);
    assert!(snap.key_set_generation >= 1);
    assert_eq!(snap.keys.len(), 1);

    // Witness the old row before installing the barrier.
    let before: Result<OrgStoreRotationWitness, OrgKekFenceError> = post_org(
        origin,
        &org,
        "witness",
        &serde_json::json!({ "oldKekId": KEK_ID_1 }),
    )
    .await;
    assert_eq!(before.expect("witness").old_rows, 1);

    // Phase 2 & 3: switch doc to KEK 2 write, raise ledger floor, install barrier, rewrap.
    let _: bool = post_org(
        origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase2_kek_json() }),
    )
    .await;
    let _: Result<u32, KekLedgerError> = post_ledger(
        origin,
        "raise-write-floor",
        &serde_json::json!({ "generation": 2 }),
    )
    .await;
    let _: Result<OrgFloorState, OrgKekFenceError> = post_org(
        origin,
        &org,
        "install-floor",
        &serde_json::json!({ "targetGeneration": 2 }),
    )
    .await;
    let rewrap: Result<OrgRewrapReceipt, OrgKekFenceError> = post_org(
        origin,
        &org,
        "rewrap-keys",
        &serde_json::json!({ "oldKekId": KEK_ID_1 }),
    )
    .await;
    let rewrap = rewrap.expect("rewrap succeeds");
    assert_eq!(rewrap.rewrapped_count, 1);
    assert_eq!(rewrap.old_rows_remaining, 0);
    assert_eq!(rewrap.floor_installed, 2);
    assert!(!rewrap.needs_resweep);

    // Verify the same row is now under KEK 2 and opens to the exact same derived public key.
    let keys: Vec<KeySummaryRow> = post_org(origin, &org, "list-keys", &()).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].kid, created.kid);
    assert_eq!(keys[0].kek_id.as_deref(), Some(KEK_ID_2));

    let unwrapped: Result<Vec<u8>, EnvelopeCustodyError> = post_org(
        origin,
        &org,
        "unwrap-key",
        &serde_json::json!({ "kid": created.kid }),
    )
    .await;
    assert_eq!(
        unwrapped.expect("rewrapped row unwraps under KEK 2"),
        created.derived_public_key_bytes
    );

    host.close().await;
}

#[tokio::test]
async fn v6_workerd_quota_seeded_at_q_minus_1_spent_by_org_a_refuses_org_b() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin();
    let org_a = org_id("04");
    let org_b = org_id("05");

    let _: bool = post_ledger(
        origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let seeded: Result<(), KekLedgerError> = post_ledger(
        origin,
        "seed-reservation-count",
        &serde_json::json!({ "generation": 1, "count": KEK_QUOTA_PER_GENERATION - 1 }),
    )
    .await;
    seeded.expect("seed Q-1");

    for org in [&org_a, &org_b] {
        let _: bool = post_org(
            origin,
            org,
            "set-clock",
            &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
        )
        .await;
        let _: bool = post_org(
            origin,
            org,
            "set-kek-doc",
            &serde_json::json!({ "kekDocJson": phase1_kek_json() }),
        )
        .await;
        let _: Result<OrgFloorState, OrgKekFenceError> =
            post_org(origin, org, "sync-floor", &()).await;
    }

    // Org A spends the final slot.
    let ok_a: Result<CreatedKeyResponse, OrgKekFenceError> =
        post_org(origin, &org_a, "create-fenced-key", &()).await;
    ok_a.expect("Org A consumes final slot");

    let count_after_a: Result<u64, KekLedgerError> = post_ledger(
        origin,
        "reservations-committed",
        &serde_json::json!({ "generation": 1 }),
    )
    .await;
    assert_eq!(count_after_a.expect("count"), KEK_QUOTA_PER_GENERATION);

    // Org B is refused before any seal.
    let err_b: Result<CreatedKeyResponse, OrgKekFenceError> =
        post_org(origin, &org_b, "create-fenced-key", &()).await;
    assert_eq!(
        err_b.unwrap_err(),
        OrgKekFenceError::Ledger {
            error: KekLedgerError::KekQuotaExhausted { generation: 1 }
        }
    );
    let keys_b: Vec<KeySummaryRow> = post_org(origin, &org_b, "list-keys", &()).await;
    assert!(keys_b.is_empty());

    let count_after_b: Result<u64, KekLedgerError> = post_ledger(
        origin,
        "reservations-committed",
        &serde_json::json!({ "generation": 1 }),
    )
    .await;
    assert_eq!(
        count_after_b.expect("counter persists"),
        KEK_QUOTA_PER_GENERATION
    );

    host.close().await;
}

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

        // Persist org_restored at floor 0 with its KEK-1 row while FleetRegistryObject stays at floor 2.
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
    // CentralObject MUST automatically sync from FLEET_REGISTRY on reopen -> floor 2, needs_resweep = true!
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
