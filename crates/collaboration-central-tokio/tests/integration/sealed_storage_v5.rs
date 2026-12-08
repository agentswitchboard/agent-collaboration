//! pq/DEL-01 Step 10 (V5, Dispositions F9 & F10) on the Tokio Central host:
//! - Agreed 99-byte Envelope v1 vector, every AAD field swap, and ordered
//!   boundary evidence proving fixed-header & row/header `kek_id` mismatches
//!   fail BEFORE AAD build or KEK lookup.
//! - Corrupted `public_key` and missing KEK refused (`SigningKeyTampered` /
//!   `KekUnavailable`) on BOTH snapshot/publication AND real issuance.
//! - Storage secret scan across DB + `-wal` + `-shm` at every operation cut
//!   (issue, re-wrap, retire on warmed owner, reopen) plus separately
//!   identified seeded positive controls for raw seed, expanded ML-DSA-65
//!   private key (4,032 B), and seed-form PKCS#8 (54 B) on every scoped path.

use aws_lc_rs::encoding::AsRawBytes as _;
use aws_lc_rs::signature::{ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use collaboration_central_conformance::crypto_port_vectors as vectors;
use collaboration_central_core::kek_ledger::KekLedgerPort as _;
use collaboration_central_core::org_kek_fence::{
    install_org_commit_floor, rewrap_org_signing_keys,
};
use collaboration_central_core::storage_secret_scanner::{
    SecretFormKind, SecretScanTargets, scan_bytes_for_secrets,
};
use collaboration_central_core::ticket_key_custody::{
    STAGE_INTERVAL_MS, TICKET_SKEW_MS, TicketIssuanceClaims, TicketKeyCustodyError,
    TicketKeyOwnerCache, activate_ticket_signing_key, issue_workspace_capability_ticket,
    read_validated_key_set_snapshot, retire_ticket_signing_key, stage_ticket_signing_key_with_seed,
};
use collaboration_central_core::ticket_key_envelope::{
    ENVELOPE_V1_AAD_PREFIX, ENVELOPE_V1_BYTES, EnvelopeAadInputs, EnvelopeCustodyError,
    KekDocument, KekId, StoredTicketKeyRow, TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE,
    UnwrapBoundaryStage, build_envelope_v1_aad, seal_signing_seed_with_fixed_nonce,
    unwrap_and_derive_signing_key_with_trace,
};
use collaboration_central_tokio::{
    NativeKekLedger, NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap,
    open_tokio_org_store,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{
    Aes256GcmKekMaterial, Aes256GcmKeyWrap as _, Clock, KeyWrapFailure, MlDsa65Seed, SyncTime,
    WrappedSeed,
};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use uuid::Uuid;
use workspace_capability_ticket::{
    MachineId, PersonId, WorkspaceGrant, WorkspaceId, WorkspacePermissions,
};
use zeroize::Zeroizing;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
const BASE_MS: i64 = 1_861_920_000_000;

#[derive(Clone)]
struct HeldClock(Arc<AtomicI64>);

impl HeldClock {
    fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }

    fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    fn advance(&self, delta_ms: i64) -> i64 {
        self.0.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }
}

impl Clock for HeldClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000005{suffix}\""))
        .expect("org id")
}

fn pinned_vector_kek_doc() -> KekDocument {
    let kek_id = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII).expect("utf8");
    let raw = format!(
        r#"[{{"kek_id":"{kek_id}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode(vectors::ENVELOPE_V1_KEK),
    );
    KekDocument::parse_json(&raw).expect("vector kek doc")
}

fn phase1_kek_doc() -> KekDocument {
    let raw = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"read"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("phase 1 doc")
}

fn phase2_kek_doc() -> KekDocument {
    let raw = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"read"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("phase 2 doc")
}

fn missing_kek1_doc() -> KekDocument {
    let raw = format!(
        r#"[{{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("missing kek1 doc")
}

fn sample_claims(issued_at_ms: i64, expires_at_ms: i64) -> TicketIssuanceClaims {
    let person_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000901").expect("person");
    let machine_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000902").expect("machine");
    let ws_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000903").expect("workspace");
    TicketIssuanceClaims {
        person_id: PersonId::from_bytes(*person_uuid.as_bytes()).expect("person"),
        machine_id: MachineId::from_bytes(*machine_uuid.as_bytes()).expect("machine"),
        issued_at_ms: u64::try_from(issued_at_ms).expect("u64"),
        expires_at_ms: u64::try_from(expires_at_ms).expect("u64"),
        organization_revision: 1,
        person_revision: 1,
        grants: vec![WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(*ws_uuid.as_bytes()).expect("ws"),
            permissions: WorkspacePermissions::from_byte(0b0000_0001).expect("read"),
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }],
    }
}

fn fixed_seed_scan_targets() -> SecretScanTargets {
    // Separate synthetic aws-lc-rs key pair to obtain the real 4,032-byte FIPS 204
    // expanded private key (never exposed by the product signing handle).
    let synthetic = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &vectors::ML_DSA_65_FIXED_SEED)
        .expect("synthetic ML-DSA-65 key pair");
    let expanded = synthetic
        .private_key()
        .as_raw_bytes()
        .expect("expanded private key")
        .as_ref()
        .to_vec();
    assert_eq!(expanded.len(), 4_032);
    SecretScanTargets {
        raw_seed: vectors::ML_DSA_65_FIXED_SEED,
        expanded_private_key: expanded,
        pkcs8_seed_form: vectors::ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM.to_vec(),
    }
}

fn scan_sqlite_trio(db_path: &Path, cut_label: &str, targets: &SecretScanTargets) {
    let wal_path = db_path.with_extension("sqlite-wal");
    let shm_path = db_path.with_extension("sqlite-shm");
    for (suffix, path) in [("db", db_path), ("wal", &wal_path), ("shm", &shm_path)] {
        if path.exists() {
            let bytes = fs::read(path).expect("read sqlite persistence file");
            let hits = scan_bytes_for_secrets(&format!("{cut_label}:{suffix}"), &bytes, targets);
            assert!(
                hits.is_empty(),
                "secret material leaked in {cut_label}:{suffix}: {hits:?}"
            );
        }
    }
}

#[tokio::test]
async fn v5_envelope_vector_all_aad_mismatches_and_ordered_boundary_evidence() {
    let kek_id_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII).expect("utf8");
    let org_str = std::str::from_utf8(&vectors::ENVELOPE_V1_ORGANIZATION_ID_ASCII).expect("utf8");
    let kid_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KID_ASCII).expect("utf8");
    let org: OrganizationId = serde_json::from_str(&format!("\"{org_str}\"")).expect("org");
    let keks = pinned_vector_kek_doc();

    // 1. Exact AAD and exact 99-byte fixed-nonce seal match pinned spike vectors.
    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: kek_id_str,
        organization_id: org_str,
        kid: kid_str,
        algorithm: TICKET_KEY_ALGORITHM,
        key_purpose: TICKET_KEY_PURPOSE,
    });
    assert_eq!(aad.as_slice(), vectors::ENVELOPE_V1_AAD);

    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let sealed = seal_signing_seed_with_fixed_nonce(
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        kid_str,
        &seed,
        vectors::ENVELOPE_V1_NONCE,
    )
    .await
    .expect("fixed-nonce seal");
    assert_eq!(sealed.envelope_bytes(), &vectors::ENVELOPE_V1_BYTES);

    // 2. Valid open visits every boundary stage in exact §4.3 order.
    let valid_row = StoredTicketKeyRow {
        kid: kid_str,
        organization_id: org_str,
        key_purpose: TICKET_KEY_PURPOSE,
        algorithm: TICKET_KEY_ALGORITHM,
        public_key: &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW,
        wrapped_seed: &vectors::ENVELOPE_V1_BYTES,
        kek_id: kek_id_str,
    };
    let mut stages = Vec::new();
    let validated = unwrap_and_derive_signing_key_with_trace(
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        &valid_row,
        &mut |s| stages.push(s),
    )
    .await
    .expect("valid pinned envelope opens");
    assert_eq!(
        validated.derived_public_key(),
        &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW
    );
    assert_eq!(
        stages,
        vec![
            UnwrapBoundaryStage::RowScopeChecked,
            UnwrapBoundaryStage::LengthChecked,
            UnwrapBoundaryStage::FixedHeaderChecked,
            UnwrapBoundaryStage::HeaderKekIdParsed,
            UnwrapBoundaryStage::RowKekIdMatched,
            UnwrapBoundaryStage::AadBuilt,
            UnwrapBoundaryStage::KekLookupAttempted,
            UnwrapBoundaryStage::AeadOpened,
            UnwrapBoundaryStage::KeyDerived,
            UnwrapBoundaryStage::PublicKeyCompared,
        ]
    );

    // 3. F9 ordered boundary evidence: fixed-header & row/header kek_id mismatches
    //    MUST fail BEFORE AadBuilt, KekLookupAttempted, and AeadOpened!
    for (label, bad_env, bad_row_kek, expected_last_stage) in [
        (
            "short-envelope-98",
            vectors::ENVELOPE_V1_BYTES[..98].to_vec(),
            kek_id_str,
            UnwrapBoundaryStage::RowScopeChecked,
        ),
        (
            "bad-version-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                b[0] = 0x02;
                b
            },
            kek_id_str,
            UnwrapBoundaryStage::LengthChecked,
        ),
        (
            "bad-aead-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                b[1] = 0x02;
                b
            },
            kek_id_str,
            UnwrapBoundaryStage::LengthChecked,
        ),
        (
            "bad-kek-id-len-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                b[2] = 0x23;
                b
            },
            kek_id_str,
            UnwrapBoundaryStage::LengthChecked,
        ),
        (
            "uppercase-header-kek-id",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                b[3..39].copy_from_slice(kek_id_str.to_uppercase().as_bytes());
                b
            },
            kek_id_str,
            UnwrapBoundaryStage::FixedHeaderChecked,
        ),
        (
            "row-header-kek-id-mismatch",
            vectors::ENVELOPE_V1_BYTES.to_vec(),
            KEK_ID_2,
            UnwrapBoundaryStage::HeaderKekIdParsed,
        ),
    ] {
        let mut trace = Vec::new();
        let row = StoredTicketKeyRow {
            wrapped_seed: &bad_env,
            kek_id: bad_row_kek,
            ..valid_row
        };
        let err = unwrap_and_derive_signing_key_with_trace(
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks,
            &org,
            &row,
            &mut |s| trace.push(s),
        )
        .await
        .unwrap_err();
        assert_eq!(err, EnvelopeCustodyError::SigningKeyTampered, "{label}");
        assert_eq!(trace.last().copied(), Some(expected_last_stage), "{label}");
        assert!(!trace.contains(&UnwrapBoundaryStage::AadBuilt), "{label}");
        assert!(
            !trace.contains(&UnwrapBoundaryStage::KekLookupAttempted),
            "{label}"
        );
        assert!(!trace.contains(&UnwrapBoundaryStage::AeadOpened), "{label}");
    }

    // 4. All 6 AAD fields swapped independently are refused by aws-lc-rs open_seed.
    let kek_handle = NativeSeedKeyWrap
        .import_kek(Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(
            vectors::ENVELOPE_V1_KEK,
        )))
        .await
        .expect("import kek");
    let wrapped = WrappedSeed::from_parts(
        vectors::ENVELOPE_V1_NONCE,
        vectors::ENVELOPE_V1_CIPHERTEXT_AND_TAG,
    );
    let aad_swaps: [(&str, Vec<u8>); 6] = [
        ("aead", {
            let mut out = Vec::new();
            out.extend_from_slice(ENVELOPE_V1_AAD_PREFIX);
            out.push(0x01);
            for f in [
                "chacha20-poly1305",
                kek_id_str,
                org_str,
                kid_str,
                TICKET_KEY_ALGORITHM,
                TICKET_KEY_PURPOSE,
            ] {
                out.extend_from_slice(&(u32::try_from(f.len()).expect("u32")).to_be_bytes());
                out.extend_from_slice(f.as_bytes());
            }
            out
        }),
        (
            "kek_id",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: KEK_ID_2,
                organization_id: org_str,
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "organization_id",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: "0195c1e0-0000-7000-8000-000000000999",
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "kid",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: "0195c1e0-0000-7000-8000-000000000998",
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "algorithm",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: kid_str,
                algorithm: "Ed25519",
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "key_purpose",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: "other_purpose",
            }),
        ),
    ];
    for (field, swapped_aad) in aad_swaps {
        assert_eq!(
            NativeSeedKeyWrap
                .open_seed(&kek_handle, &wrapped, &swapped_aad)
                .await
                .err(),
            Some(KeyWrapFailure::Unauthenticated),
            "AAD swap on {field} must fail authentication"
        );
    }
    assert_eq!(vectors::ENVELOPE_V1_BYTES.len(), ENVELOPE_V1_BYTES);
}

#[tokio::test]
async fn v5_tampered_public_key_and_missing_kek_refuse_snapshot_and_issuance() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("01");
    let keks = phase1_kek_doc();
    let missing_keks = missing_kek1_doc();

    let ledger = Arc::new(NativeKekLedger::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let store = open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let cache = TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new();

    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let staged = stage_ticket_signing_key_with_seed(
        &store,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        &clock,
        ids.as_ref(),
        seed,
    )
    .await
    .expect("stage");
    let t_now = clock.advance(STAGE_INTERVAL_MS);
    activate_ticket_signing_key(&store, &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate");

    // Clean baseline: both snapshot and real issuance succeed.
    let claims = sample_claims(t_now, t_now + 180_000);
    let snap = read_validated_key_set_snapshot(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
    )
    .await
    .expect("baseline snapshot");
    assert_eq!(snap.derived_keys.len(), 1);
    let issued = issue_workspace_capability_ticket(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        &claims,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("baseline issuance");
    assert_eq!(issued.kid, staged.kid);
    assert!(
        cache.contains_kid(&staged.kid),
        "owner cache must be warmed after clean snapshot + issuance"
    );

    // Case A0 (F9): mutate ONLY stored row kek_id on a warmed cache (wrapped_seed &
    // public_key unchanged, original KEK 1 still present in keks!) -> BOTH snapshot
    // and issuance MUST refuse SigningKeyTampered and evict the warmed entry!
    let set_row_kek_id = |kek_id: &str| {
        let store = &store;
        let kid = staged.kid.clone();
        let kek_id = kek_id.to_owned();
        async move {
            let _ = store
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE ticket_signing_keys SET kek_id = ? WHERE id = ?",
                            args: vec![SqlValue::Text(kek_id), SqlValue::Text(kid)],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .expect("update row kek_id");
        }
    };
    set_row_kek_id(KEK_ID_2).await;
    let tampered_err = TicketKeyCustodyError::Custody {
        kid: staged.kid.clone(),
        error: EnvelopeCustodyError::SigningKeyTampered,
    };
    assert_eq!(
        read_validated_key_set_snapshot(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks,
            &org
        )
        .await
        .unwrap_err(),
        tampered_err
    );
    assert!(!cache.contains_kid(&staged.kid));

    set_row_kek_id(KEK_ID_1).await;
    let _ = issue_workspace_capability_ticket(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        &claims,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("rewarm cache");
    assert!(cache.contains_kid(&staged.kid));
    set_row_kek_id(KEK_ID_2).await;
    assert_eq!(
        issue_workspace_capability_ticket(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks,
            &org,
            &claims,
            &clock,
            ids.as_ref()
        )
        .await
        .unwrap_err(),
        tampered_err
    );
    assert!(!cache.contains_kid(&staged.kid));
    set_row_kek_id(KEK_ID_1).await;
    let _ = read_validated_key_set_snapshot(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
    )
    .await
    .expect("rewarm before Case A");

    // Case A: corrupt stored public_key column -> BOTH snapshot AND issuance refuse SigningKeyTampered!
    let set_row_pk = |pk: Vec<u8>| {
        let store = &store;
        let kid = staged.kid.clone();
        async move {
            let _ = store
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE ticket_signing_keys SET public_key = ? WHERE id = ?",
                            args: vec![SqlValue::Blob(pk), SqlValue::Text(kid)],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .expect("update public_key");
        }
    };
    let mut bad_pk = staged.derived_public_key.to_vec();
    bad_pk[0] ^= 0x80;
    set_row_pk(bad_pk).await;

    assert_eq!(
        read_validated_key_set_snapshot(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks,
            &org
        )
        .await
        .unwrap_err(),
        tampered_err
    );
    assert_eq!(
        issue_workspace_capability_ticket(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks,
            &org,
            &claims,
            &clock,
            ids.as_ref()
        )
        .await
        .unwrap_err(),
        tampered_err
    );

    // Case B: restore valid public_key, remove KEK 1 -> BOTH snapshot AND issuance refuse KekUnavailable!
    set_row_pk(staged.derived_public_key.to_vec()).await;
    let missing_err = TicketKeyCustodyError::Custody {
        kid: staged.kid.clone(),
        error: EnvelopeCustodyError::KekUnavailable,
    };
    assert_eq!(
        read_validated_key_set_snapshot(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &missing_keks,
            &org
        )
        .await
        .unwrap_err(),
        missing_err
    );
    assert_eq!(
        issue_workspace_capability_ticket(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &missing_keks,
            &org,
            &claims,
            &clock,
            ids.as_ref()
        )
        .await
        .unwrap_err(),
        missing_err
    );

    store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v5_storage_scan_across_issue_rewrap_retire_reopen_warmed_eviction_and_positive_controls() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("02");
    let keks_v1 = phase1_kek_doc();
    let keks_v2 = phase2_kek_doc();
    let targets = fixed_seed_scan_targets();
    let db_path = root
        .path()
        .join("central")
        .join(format!("{}.sqlite", org.as_str()));

    let ledger = Arc::new(NativeKekLedger::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let store = open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let cache = TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new();

    // Stage -> activate -> issue (Cut 1: warmed owner + DB/-wal/-shm present on disk).
    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let staged = stage_ticket_signing_key_with_seed(
        &store,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org,
        &clock,
        ids.as_ref(),
        seed,
    )
    .await
    .expect("stage");
    let t_issue = clock.advance(STAGE_INTERVAL_MS);
    activate_ticket_signing_key(&store, &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate");
    let expires_at = t_issue + 180_000;
    let claims = sample_claims(t_issue, expires_at);
    let _issued = issue_workspace_capability_ticket(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v1,
        &org,
        &claims,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("issue");
    assert!(cache.contains_kid(&staged.kid), "owner cache is warmed");
    assert!(
        db_path.with_extension("sqlite-wal").exists(),
        "WAL exists during cut 1"
    );
    scan_sqlite_trio(&db_path, "cut1-after-issue", &targets);

    // Cut 2: KEK re-wrap (KEK 1 -> KEK 2).
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise"), 2);
    install_org_commit_floor(&store, 2, &clock, ids.as_ref())
        .await
        .expect("barrier");
    let old_kek = KekId::parse(KEK_ID_1).expect("kek1");
    let rewrap = rewrap_org_signing_keys(
        &store,
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org,
        &old_kek,
        &clock,
    )
    .await
    .expect("rewrap");
    assert_eq!(rewrap.rewrapped_count, 1);
    scan_sqlite_trio(&db_path, "cut2-after-rewrap", &targets);

    // Cut 3: retire on WARMED owner BEFORE reopen -> immediate eviction, loss of publication
    // & signing, NULL wrapped_seed & kek_id, 0 secret hits across DB/-wal/-shm.
    clock.set(expires_at + TICKET_SKEW_MS + 1);
    let _retired = retire_ticket_signing_key(
        &store,
        Some(&cache),
        &org,
        &staged.kid,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("retire");
    assert!(
        !cache.contains_kid(&staged.kid),
        "warmed owner evicted retired kid immediately"
    );
    let warmed_snap = read_validated_key_set_snapshot(
        &store,
        Some(&cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org,
    )
    .await
    .expect("warmed snapshot after retire");
    assert!(warmed_snap.derived_keys.is_empty());
    assert_eq!(
        issue_workspace_capability_ticket(
            &store,
            Some(&cache),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks_v2,
            &org,
            &claims,
            &clock,
            ids.as_ref(),
        )
        .await
        .unwrap_err(),
        TicketKeyCustodyError::NoActiveSigningKey
    );
    let nulls = store
        .read(Statement {
            sql: "SELECT wrapped_seed IS NULL, kek_id IS NULL, lifecycle FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(staged.kid.clone())],
        })
        .await
        .expect("check nulls");
    assert_eq!(
        nulls.rows.first(),
        Some(&vec![
            SqlValue::Integer(central_storage::SafeInteger::new(1).expect("1")),
            SqlValue::Integer(central_storage::SafeInteger::new(1).expect("1")),
            SqlValue::Text("retired".to_owned()),
        ])
    );
    scan_sqlite_trio(&db_path, "cut3-after-retire-warmed", &targets);

    // Cut 4: close & reopen (cold restart) -> still NULLs, no publication/signing, 0 secret hits.
    store.close().await;
    let reopened = open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let reopened_snap = read_validated_key_set_snapshot(
        &reopened,
        None,
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks_v2,
        &org,
    )
    .await
    .expect("reopened snapshot");
    assert!(reopened_snap.derived_keys.is_empty());
    assert_eq!(
        issue_workspace_capability_ticket(
            &reopened,
            None,
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            &keks_v2,
            &org,
            &claims,
            &clock,
            ids.as_ref(),
        )
        .await
        .unwrap_err(),
        TicketKeyCustodyError::NoActiveSigningKey
    );
    scan_sqlite_trio(&db_path, "cut4-after-reopen", &targets);
    reopened.close().await;

    // F10 separately identified positive controls: prove the EXACT SAME scanner detects
    // raw seed, expanded ML-DSA-65 private key, and 54-B seed-form PKCS#8 across DB, -wal, and -shm!
    let control_org = org_id("99");
    let control_db_path = root
        .path()
        .join("central")
        .join(format!("{}.sqlite", control_org.as_str()));
    let control_store = open_tokio_org_store(
        root.path(),
        &control_org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    );
    let now_rfc = "2026-12-08T00:00:00.000Z";
    for (idx, (label, payload)) in [
        ("raw-seed", targets.raw_seed.to_vec()),
        ("expanded-private-key", targets.expanded_private_key.clone()),
        ("pkcs8-seed-form", targets.pkcs8_seed_form.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        let row_id = format!("0195c1e0-0000-7000-8000-00000000990{idx}");
        let _ = control_store
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "INSERT INTO ticket_signing_keys (id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, wrapped_seed, kek_id, last_issued_expires_at_ms, staged_at_ms, created_at, updated_at) VALUES (?, ?, ?, ?, 'retired', 1, ?, ?, NULL, NULL, 0, ?, ?)",
                        args: vec![
                            SqlValue::Text(row_id),
                            SqlValue::Text(control_org.as_str().to_owned()),
                            SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                            SqlValue::Text(TICKET_KEY_ALGORITHM.to_owned()),
                            SqlValue::Blob(vec![0u8; 4]),
                            SqlValue::Blob(payload),
                            SqlValue::Text(now_rfc.to_owned()),
                            SqlValue::Text(now_rfc.to_owned()),
                        ],
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .expect("seed positive control row");
        let _ = label;
    }

    // Positive control 1: -wal detects all 3 forms BEFORE checkpoint!
    let wal_bytes =
        fs::read(control_db_path.with_extension("sqlite-wal")).expect("read control wal");
    let wal_hits = scan_bytes_for_secrets("positive-control:wal", &wal_bytes, &targets);
    for form in [
        SecretFormKind::RawSeed,
        SecretFormKind::ExpandedPrivateKey,
        SecretFormKind::Pkcs8SeedForm,
    ] {
        assert!(
            wal_hits.iter().any(|h| h.form == form),
            "WAL positive control must detect {form:?}"
        );
    }

    // Checkpoint WAL into main DB, then verify DB detects all 3 forms!
    let _ = control_store
        .read(Statement {
            sql: "PRAGMA wal_checkpoint(TRUNCATE)",
            args: Vec::new(),
        })
        .await
        .expect("checkpoint control");
    control_store.close().await;
    ledger.close().await;
    let db_bytes = fs::read(&control_db_path).expect("read control db");
    let db_hits = scan_bytes_for_secrets("positive-control:db", &db_bytes, &targets);
    for form in [
        SecretFormKind::RawSeed,
        SecretFormKind::ExpandedPrivateKey,
        SecretFormKind::Pkcs8SeedForm,
    ] {
        assert!(
            db_hits.iter().any(|h| h.form == form),
            "DB positive control must detect {form:?}"
        );
    }

    // Positive control 3: -shm path detection proof (using a separately identified seeded -shm file).
    let shm_control_path = root.path().join("central/positive-control.sqlite-shm");
    let mut shm_fixture = Vec::new();
    shm_fixture.extend_from_slice(&targets.raw_seed);
    shm_fixture.extend_from_slice(&targets.expanded_private_key);
    shm_fixture.extend_from_slice(&targets.pkcs8_seed_form);
    fs::write(&shm_control_path, &shm_fixture).expect("write shm control");
    let shm_hits = scan_bytes_for_secrets(
        "positive-control:shm",
        &fs::read(&shm_control_path).expect("read shm control"),
        &targets,
    );
    for form in [
        SecretFormKind::RawSeed,
        SecretFormKind::ExpandedPrivateKey,
        SecretFormKind::Pkcs8SeedForm,
    ] {
        assert!(
            shm_hits.iter().any(|h| h.form == form),
            "SHM positive control must detect {form:?}"
        );
    }
}
