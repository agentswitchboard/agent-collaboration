//! pq/DEL-01 Step 10 (V5, Dispositions F9 & F10) on real local `workerd`:
//! - Agreed 99-byte Envelope v1 vector + every AAD field swap in BOTH
//!   directions (Tokio <-> workerd) + ordered boundary evidence proving
//!   fixed-header & row/header `kek_id` mismatches fail BEFORE AAD build or
//!   KEK lookup.
//! - Corrupted `public_key` & missing KEK refused on BOTH snapshot/publication
//!   AND real issuance, paired with a clean real-workerd issuance accepted by
//!   Tokio's shared Rust verifier (`workspace-capability-ticket` + `NativeMlDsa65`).
//! - Logical DO dump enumerating EVERY BLOB/TEXT column across EVERY DO table
//!   at every operation cut (issue, re-wrap, retire on warmed DO, restart),
//!   plus separately identified seeded positive controls for all 3 secret forms
//!   (raw seed, 4,032-B expanded key, 54-B seed-form PKCS#8), explicitly
//!   labelling DO physical storage, PITR, and backups as unobserved.

use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_conformance::crypto_port_vectors as vectors;
use collaboration_central_core::kek_ledger::KekLedgerError;
use collaboration_central_core::org_kek_fence::{
    OrgFloorState, OrgKekFenceError, OrgRewrapReceipt,
};
use collaboration_central_core::storage_secret_scanner::{
    SecretFormKind, SecretScanTargets, scan_bytes_for_secrets,
};
use collaboration_central_core::ticket_key_custody::{
    KeyLifecycleTransitionReceipt, STAGE_INTERVAL_MS, TICKET_SKEW_MS, TicketKeyCustodyError,
    TicketKeyLifecycle,
};
use collaboration_central_core::ticket_key_envelope::{
    ENVELOPE_V1_AAD_PREFIX, EnvelopeAadInputs, EnvelopeCustodyError, KekDocument,
    StoredTicketKeyRow, TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE, UnwrapBoundaryStage,
    build_envelope_v1_aad, parse_envelope_v1_with_trace, seal_signing_seed,
    unwrap_and_derive_signing_key_with_trace,
};
use collaboration_central_tokio::{
    NativeMlDsa65, NativeSeedKeyWrap, synthetic_expanded_ml_dsa_65_private_key,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    Aes256GcmKekMaterial, Aes256GcmKeyWrap as _, KeyWrapFailure, MlDsa65Seed,
    MlDsa65Verification as _, SignatureValidity,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, atomic::AtomicI64};
use uuid::Uuid;
use workspace_capability_ticket::{
    AuthorityContext, KeyAlgorithm, KeyPurpose, KeyValidationStatus, MachineId,
    OrganizationId as TicketOrgId, PersonId, SignatureCheckOutcome, TicketKeyEntry, TicketKeyId,
    ValidatedTicketKeySet, prepare_ticket_verification,
};
use zeroize::Zeroizing;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
const BASE_MS: i64 = 1_861_920_000_000;
const PERSON_ID: &str = "0195c1e0-0000-7000-8000-000000000901";
const MACHINE_ID: &str = "0195c1e0-0000-7000-8000-000000000902";
const WORKSPACE_ID: &str = "0195c1e0-0000-7000-8000-000000000903";

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000006{suffix}\""))
        .expect("org id")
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

fn missing_kek1_json() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderedBoundaryWitness {
    case: String,
    error: EnvelopeCustodyError,
    stages: Vec<UnwrapBoundaryStage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct V5EnvelopeCheckResponse {
    aad_matches_pinned: bool,
    fixed_nonce_seal_matches_pinned: bool,
    pinned_open_stages: Vec<UnwrapBoundaryStage>,
    pinned_open_matches_public_key: bool,
    tokio_envelope_open_matches_public_key: bool,
    boundary_witnesses: Vec<OrderedBoundaryWitness>,
    pinned_aad_swaps_refused: Vec<String>,
    tokio_aad_swaps_refused: Vec<String>,
    worker_sealed_envelope: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedKeyJson {
    kid: String,
    #[expect(dead_code, reason = "present on wire")]
    kek_id: String,
    #[expect(dead_code, reason = "present on wire")]
    derived_public_key_bytes: Vec<u8>,
    #[expect(dead_code, reason = "present on wire")]
    log_seq: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssuedTicketJson {
    token: String,
    kid: String,
    #[expect(dead_code, reason = "present on wire")]
    lifecycle_at_release: TicketKeyLifecycle,
    #[expect(dead_code, reason = "present on wire")]
    derived_public_key_bytes: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotKeyJson {
    kid: String,
    lifecycle: TicketKeyLifecycle,
    derived_public_key_bytes: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotResponseJson {
    #[expect(dead_code, reason = "present on wire")]
    cut_seq: i64,
    key_set_generation: u64,
    keys: Vec<SnapshotKeyJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyNullsJson {
    wrapped_seed_is_null: bool,
    kek_id_is_null: bool,
    lifecycle: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogicalCellDump {
    column: String,
    kind: String,
    bytes: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogicalTableDump {
    table: String,
    #[expect(dead_code, reason = "present on wire")]
    row_count: usize,
    cells: Vec<LogicalCellDump>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogicalDumpResponse {
    scope: String,
    unobserved: Vec<String>,
    tables: Vec<LogicalTableDump>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheStateJson {
    cached: bool,
}

async fn post_ledger<T: DeserializeOwned>(origin: &str, op: &str, body: &impl Serialize) -> T {
    let response = workerd_control_http_client()
        .post(format!("{origin}/test-support/ticket-custody/ledger/{op}"))
        .json(body)
        .send()
        .await
        .expect("ledger request");
    assert_eq!(response.status(), 200, "ledger {op} failed");
    response.json().await.expect("ledger json")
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
        .expect("org request");
    assert_eq!(response.status(), 200, "org {op} failed");
    response.json().await.expect("org json")
}

fn fixed_seed_targets() -> SecretScanTargets {
    let expanded = synthetic_expanded_ml_dsa_65_private_key(&vectors::ML_DSA_65_FIXED_SEED)
        .expect("expanded ML-DSA-65 key");
    assert_eq!(expanded.len(), 4_032);
    SecretScanTargets {
        raw_seed: vectors::ML_DSA_65_FIXED_SEED,
        expanded_private_key: expanded,
        pkcs8_seed_form: vectors::ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM.to_vec(),
    }
}

fn scan_logical_dump(
    dump: &LogicalDumpResponse,
    cut_label: &str,
    targets: &SecretScanTargets,
) -> Vec<collaboration_central_core::storage_secret_scanner::SecretScanHit> {
    assert_eq!(dump.scope, "logical-do-sqlite-only");
    assert_eq!(
        dump.unobserved,
        vec![
            "do-physical-storage".to_owned(),
            "do-pitr".to_owned(),
            "do-backups".to_owned(),
        ]
    );
    let mut hits = Vec::new();
    for table in &dump.tables {
        for cell in &table.cells {
            let loc = format!("{cut_label}:{}.{}:{}", table.table, cell.column, cell.kind);
            hits.extend(scan_bytes_for_secrets(&loc, &cell.bytes, targets));
        }
    }
    hits
}

#[tokio::test]
async fn v5_workerd_envelope_vector_bidirectional_aad_mismatches_and_ordered_boundaries() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin();
    let org_target = org_id("01");

    let kek_id_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII).expect("utf8");
    let org_str = std::str::from_utf8(&vectors::ENVELOPE_V1_ORGANIZATION_ID_ASCII).expect("utf8");
    let kid_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KID_ASCII).expect("utf8");
    let vec_org: OrganizationId = serde_json::from_str(&format!("\"{org_str}\"")).expect("org");
    let vec_keks = KekDocument::parse_json(&format!(
        r#"[{{"kek_id":"{kek_id_str}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode(vectors::ENVELOPE_V1_KEK),
    ))
    .expect("vec keks");

    // 1. Seal a fresh production-nonce Envelope v1 on Tokio to send to workerd.
    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let tokio_sealed = seal_signing_seed(
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &vec_keks,
        &vec_org,
        kid_str,
        &seed,
    )
    .await
    .expect("Tokio seals fresh envelope");

    // 2. Drive workerd V5 envelope checks (seal pinned, open pinned, open Tokio, ordered boundaries, all 6 AAD swaps on both).
    let report: V5EnvelopeCheckResponse = post_org(
        origin,
        &org_target,
        "v5-envelope-checks",
        &serde_json::json!({ "tokioSealedEnvelope": tokio_sealed.envelope_bytes().to_vec() }),
    )
    .await;

    assert!(report.aad_matches_pinned);
    assert!(report.fixed_nonce_seal_matches_pinned);
    assert!(report.pinned_open_matches_public_key);
    assert!(report.tokio_envelope_open_matches_public_key);
    assert_eq!(report.pinned_open_stages.len(), 10);

    // Verify ordered boundary witnesses on workerd: EVERY fixed-header / row-kek mismatch
    // stopped BEFORE AadBuilt, KekLookupAttempted, and AeadOpened!
    assert_eq!(report.boundary_witnesses.len(), 6);
    for witness in &report.boundary_witnesses {
        assert_eq!(
            witness.error,
            EnvelopeCustodyError::SigningKeyTampered,
            "{}",
            witness.case
        );
        assert!(
            !witness.stages.contains(&UnwrapBoundaryStage::AadBuilt),
            "{} must fail before AadBuilt",
            witness.case
        );
        assert!(
            !witness
                .stages
                .contains(&UnwrapBoundaryStage::KekLookupAttempted),
            "{} must fail before KekLookupAttempted",
            witness.case
        );
        assert!(
            !witness.stages.contains(&UnwrapBoundaryStage::AeadOpened),
            "{} must fail before AeadOpened",
            witness.case
        );
    }

    let expected_swaps = vec![
        "aead".to_owned(),
        "kek_id".to_owned(),
        "organization_id".to_owned(),
        "kid".to_owned(),
        "algorithm".to_owned(),
        "key_purpose".to_owned(),
    ];
    assert_eq!(report.pinned_aad_swaps_refused, expected_swaps);
    assert_eq!(report.tokio_aad_swaps_refused, expected_swaps);

    // 3. Reverse direction: Tokio opens workerd's fresh-nonce envelope AND refuses all 6 AAD swaps on it!
    let mut stages = Vec::new();
    let opened_on_tokio = unwrap_and_derive_signing_key_with_trace(
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &vec_keks,
        &vec_org,
        &StoredTicketKeyRow {
            kid: kid_str,
            organization_id: org_str,
            key_purpose: TICKET_KEY_PURPOSE,
            algorithm: TICKET_KEY_ALGORITHM,
            public_key: &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW,
            wrapped_seed: &report.worker_sealed_envelope,
            kek_id: kek_id_str,
        },
        &mut |s| stages.push(s),
    )
    .await
    .expect("Tokio opens workerd's fresh envelope");
    assert_eq!(
        opened_on_tokio.derived_public_key(),
        &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW
    );

    let mut dummy = |_s: UnwrapBoundaryStage| {};
    let parsed_worker =
        parse_envelope_v1_with_trace(&report.worker_sealed_envelope, &mut dummy).expect("parse");
    let kek_handle = NativeSeedKeyWrap
        .import_kek(Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(
            vectors::ENVELOPE_V1_KEK,
        )))
        .await
        .expect("import kek");
    let mut bad_aead = Vec::new();
    bad_aead.extend_from_slice(ENVELOPE_V1_AAD_PREFIX);
    bad_aead.push(0x01);
    for f in [
        "chacha20-poly1305",
        kek_id_str,
        org_str,
        kid_str,
        TICKET_KEY_ALGORITHM,
        TICKET_KEY_PURPOSE,
    ] {
        bad_aead.extend_from_slice(&(u32::try_from(f.len()).expect("u32")).to_be_bytes());
        bad_aead.extend_from_slice(f.as_bytes());
    }
    for (field, swapped) in [
        ("aead", bad_aead),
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
    ] {
        assert_eq!(
            NativeSeedKeyWrap
                .open_seed(&kek_handle, &parsed_worker.wrapped_seed, &swapped)
                .await
                .err(),
            Some(KeyWrapFailure::Unauthenticated),
            "Tokio must refuse workerd envelope under swapped AAD field {field}"
        );
    }

    host.close().await;
}

#[tokio::test]
async fn v5_workerd_tampered_public_key_missing_kek_and_clean_cross_host_issuance() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin();
    let org = org_id("02");

    let _: bool = post_ledger(
        origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_MS }),
    )
    .await;
    let _: bool = post_org(
        origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_MS }),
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

    let staged: Result<StagedKeyJson, TicketKeyCustodyError> =
        post_org(origin, &org, "stage-key-with-fixed-seed", &()).await;
    let staged = staged.expect("stage");
    let t_now = BASE_MS + STAGE_INTERVAL_MS;
    let _: bool = post_org(
        origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": t_now }),
    )
    .await;
    let _: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;

    // 1. F9 clean cross-host pair: workerd real Central issues ticket & derived publication,
    //    Tokio/shared Rust verifier (`workspace-capability-ticket` + `NativeMlDsa65`) accepts it!
    let snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;
    let snap = snap.expect("clean snapshot");
    assert_eq!(snap.keys.len(), 1);
    let issued: Result<IssuedTicketJson, TicketKeyCustodyError> = post_org(
        origin,
        &org,
        "issue-ticket",
        &serde_json::json!({
            "personId": PERSON_ID,
            "machineId": MACHINE_ID,
            "workspaceId": WORKSPACE_ID,
            "issuedAtMs": t_now,
            "expiresAtMs": t_now + 180_000,
        }),
    )
    .await;
    let issued = issued.expect("clean workerd issuance");
    assert_eq!(issued.kid, staged.kid);

    let key_set = ValidatedTicketKeySet::try_new(
        snap.key_set_generation,
        snap.keys.iter().map(|k| TicketKeyEntry {
            kid: TicketKeyId::from_bytes(*Uuid::parse_str(&k.kid).expect("kid").as_bytes())
                .expect("kid"),
            algorithm: KeyAlgorithm::MlDsa65,
            purpose: KeyPurpose::WorkspaceCapabilityTicket,
            state: k.lifecycle.to_ticket_key_state(),
            public_key: k.derived_public_key_bytes.clone(),
            validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
        }),
    )
    .expect("valid key set");
    let ctx = AuthorityContext::for_daemon(
        TicketOrgId::from_bytes(*Uuid::parse_str(org.as_str()).expect("org").as_bytes())
            .expect("org"),
        PersonId::from_bytes(*Uuid::parse_str(PERSON_ID).expect("p").as_bytes()).expect("p"),
        MachineId::from_bytes(*Uuid::parse_str(MACHINE_ID).expect("m").as_bytes()).expect("m"),
        &key_set,
    );
    let pending = prepare_ticket_verification(
        issued.token.as_bytes(),
        &ctx,
        u64::try_from(t_now).expect("u64"),
    )
    .expect("workerd ticket passes shared Rust decoding & authority binding");
    let validity = NativeMlDsa65
        .verify_ml_dsa_65(
            pending.public_key(),
            pending.signed_message(),
            pending.signature(),
        )
        .await
        .expect("Tokio verifies workerd signature");
    assert_eq!(validity, SignatureValidity::Valid);
    let _verified = pending
        .finish(SignatureCheckOutcome::Valid)
        .expect("Tokio accepts real workerd Central ticket");

    // 1b. F9 warmed row-kek_id-only corruption: confirm owner cache is warmed, mutate ONLY
    //     SQLite column kek_id to KEK_ID_2 (wrapped_seed & public_key untouched, KEK 1 still
    //     present in KekDocument!) -> BOTH snapshot and issuance MUST refuse SigningKeyTampered
    //     and evict the warmed cache entry!
    let issue_payload = serde_json::json!({
        "personId": PERSON_ID,
        "machineId": MACHINE_ID,
        "workspaceId": WORKSPACE_ID,
        "issuedAtMs": t_now,
        "expiresAtMs": t_now + 180_000,
    });
    let kid_body = serde_json::json!({ "kid": staged.kid });
    let tampered_err = TicketKeyCustodyError::Custody {
        kid: staged.kid.clone(),
        error: EnvelopeCustodyError::SigningKeyTampered,
    };
    assert!(post_org::<bool>(origin, &org, "inspect-cache-contains", &kid_body).await);
    let _: bool = post_org(
        origin,
        &org,
        "corrupt-row-kek-id",
        &serde_json::json!({ "kid": staged.kid, "kekId": KEK_ID_2 }),
    )
    .await;
    assert_eq!(
        post_org::<Result<SnapshotResponseJson, TicketKeyCustodyError>>(
            origin,
            &org,
            "snapshot-key-set",
            &()
        )
        .await
        .unwrap_err(),
        tampered_err
    );
    assert!(!post_org::<bool>(origin, &org, "inspect-cache-contains", &kid_body).await);

    let _: bool = post_org(
        origin,
        &org,
        "corrupt-row-kek-id",
        &serde_json::json!({ "kid": staged.kid, "kekId": KEK_ID_1 }),
    )
    .await;
    assert!(
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            origin,
            &org,
            "issue-ticket",
            &issue_payload
        )
        .await
        .is_ok()
    );
    assert!(post_org::<bool>(origin, &org, "inspect-cache-contains", &kid_body).await);
    let _: bool = post_org(
        origin,
        &org,
        "corrupt-row-kek-id",
        &serde_json::json!({ "kid": staged.kid, "kekId": KEK_ID_2 }),
    )
    .await;
    assert_eq!(
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            origin,
            &org,
            "issue-ticket",
            &issue_payload
        )
        .await
        .unwrap_err(),
        tampered_err
    );
    assert!(!post_org::<bool>(origin, &org, "inspect-cache-contains", &kid_body).await);
    let _: bool = post_org(
        origin,
        &org,
        "corrupt-row-kek-id",
        &serde_json::json!({ "kid": staged.kid, "kekId": KEK_ID_1 }),
    )
    .await;
    let _: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;

    // 2. Corrupt stored public_key column -> BOTH snapshot AND issuance refuse SigningKeyTampered!
    let _: bool = post_org(origin, &org, "corrupt-public-key", &kid_body).await;
    let tampered_snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;
    assert_eq!(tampered_snap.unwrap_err(), tampered_err);
    let tampered_issue: Result<IssuedTicketJson, TicketKeyCustodyError> =
        post_org(origin, &org, "issue-ticket", &issue_payload).await;
    assert_eq!(tampered_issue.unwrap_err(), tampered_err);

    // 3. Flip bit back to restore valid public_key, remove KEK 1 -> BOTH snapshot AND issuance refuse KekUnavailable!
    let _: bool = post_org(origin, &org, "corrupt-public-key", &kid_body).await;
    let _: bool = post_org(
        origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": missing_kek1_json() }),
    )
    .await;
    let missing_err = TicketKeyCustodyError::Custody {
        kid: staged.kid.clone(),
        error: EnvelopeCustodyError::KekUnavailable,
    };
    let missing_snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;
    assert_eq!(missing_snap.unwrap_err(), missing_err);
    let missing_issue: Result<IssuedTicketJson, TicketKeyCustodyError> =
        post_org(origin, &org, "issue-ticket", &issue_payload).await;
    assert_eq!(missing_issue.unwrap_err(), missing_err);

    host.close().await;
}

#[tokio::test]
async fn v5_workerd_do_logical_dump_cuts_warmed_retire_restart_and_positive_controls() {
    let persistence = tempfile::TempDir::new().expect("persistence dir");
    std::fs::set_permissions(persistence.path(), std::fs::Permissions::from_mode(0o700))
        .expect("0700 persistence dir");
    let org = org_id("03");
    let control_org = org_id("99");
    let targets = fixed_seed_targets();
    let t_issue = BASE_MS + STAGE_INTERVAL_MS;
    let expires_at = t_issue + 180_000;
    let kid: String;

    // Phase 1: issue -> re-wrap -> retire on warmed DO, scanning logical dump at EVERY cut!
    {
        let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
        let host = WorkerdHost::open_with_persistence(clock, persistence.path())
            .await
            .unwrap();
        let origin = host.public_origin();

        let _: bool = post_ledger(
            origin,
            "set-clock",
            &serde_json::json!({ "unixMillis": BASE_MS }),
        )
        .await;
        let _: bool = post_org(
            origin,
            &org,
            "set-clock",
            &serde_json::json!({ "unixMillis": BASE_MS }),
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

        let staged: Result<StagedKeyJson, TicketKeyCustodyError> =
            post_org(origin, &org, "stage-key-with-fixed-seed", &()).await;
        let staged = staged.expect("stage fixed seed");
        kid = staged.kid;

        let _: bool = post_org(
            origin,
            &org,
            "set-clock",
            &serde_json::json!({ "unixMillis": t_issue }),
        )
        .await;
        let _: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
            origin,
            &org,
            "activate-key",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        let _: Result<IssuedTicketJson, TicketKeyCustodyError> = post_org(
            origin,
            &org,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_issue,
                "expiresAtMs": expires_at,
            }),
        )
        .await;

        // Cut 1: after issue (warmed DO).
        let cached: CacheStateJson = post_org(
            origin,
            &org,
            "cache-state",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(cached.cached, "DO owner cache must be warmed after issue");
        let dump1: LogicalDumpResponse = post_org(origin, &org, "logical-dump", &()).await;
        assert!(
            scan_logical_dump(&dump1, "workerd-cut1-issue", &targets).is_empty(),
            "cut 1 leaked secret bytes"
        );

        // Cut 2: after KEK re-wrap (KEK 1 -> KEK 2).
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
        let _: bool = post_org(
            origin,
            &org,
            "set-kek-doc",
            &serde_json::json!({ "kekDocJson": phase2_kek_json() }),
        )
        .await;
        let rewrap: Result<OrgRewrapReceipt, OrgKekFenceError> = post_org(
            origin,
            &org,
            "rewrap-keys",
            &serde_json::json!({ "oldKekId": KEK_ID_1 }),
        )
        .await;
        assert_eq!(rewrap.expect("rewrap").rewrapped_count, 1);
        let dump2: LogicalDumpResponse = post_org(origin, &org, "logical-dump", &()).await;
        assert!(
            scan_logical_dump(&dump2, "workerd-cut2-rewrap", &targets).is_empty(),
            "cut 2 leaked secret bytes"
        );

        // Cut 3: retire on WARMED DO BEFORE restart -> immediate cache eviction, loss of
        // publication & signing, wrapped_seed IS NULL & kek_id IS NULL, 0 secret hits!
        let _: bool = post_org(
            origin,
            &org,
            "set-clock",
            &serde_json::json!({ "unixMillis": expires_at + TICKET_SKEW_MS + 1 }),
        )
        .await;
        let retired: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
            origin,
            &org,
            "retire-key",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert_eq!(
            retired.expect("retire").lifecycle,
            TicketKeyLifecycle::Retired
        );
        let cached_after: CacheStateJson = post_org(
            origin,
            &org,
            "cache-state",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(
            !cached_after.cached,
            "warmed DO must evict retired kid immediately"
        );
        let warmed_snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
            post_org(origin, &org, "snapshot-key-set", &()).await;
        assert!(warmed_snap.expect("warmed snap").keys.is_empty());
        let warmed_issue: Result<IssuedTicketJson, TicketKeyCustodyError> = post_org(
            origin,
            &org,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_issue,
                "expiresAtMs": expires_at,
            }),
        )
        .await;
        assert_eq!(
            warmed_issue.unwrap_err(),
            TicketKeyCustodyError::NoActiveSigningKey
        );
        let nulls: KeyNullsJson = post_org(
            origin,
            &org,
            "inspect-key-nulls",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(nulls.wrapped_seed_is_null);
        assert!(nulls.kek_id_is_null);
        assert_eq!(nulls.lifecycle, "retired");
        let dump3: LogicalDumpResponse = post_org(origin, &org, "logical-dump", &()).await;
        assert!(
            scan_logical_dump(&dump3, "workerd-cut3-retire-warmed", &targets).is_empty(),
            "cut 3 leaked secret bytes"
        );

        host.close().await;
    }

    // Cut 4: reopen fresh workerd on same persistence dir -> still NULLs, no publication/signing, 0 secret hits!
    let clock = Arc::new(HeldClock(AtomicI64::new(expires_at + TICKET_SKEW_MS + 1)));
    let host = WorkerdHost::open_with_persistence(clock, persistence.path())
        .await
        .unwrap();
    let origin = host.public_origin();
    let _: bool = post_org(
        origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": phase2_kek_json() }),
    )
    .await;
    let nulls_reopened: KeyNullsJson = post_org(
        origin,
        &org,
        "inspect-key-nulls",
        &serde_json::json!({ "kid": kid }),
    )
    .await;
    assert!(nulls_reopened.wrapped_seed_is_null);
    assert!(nulls_reopened.kek_id_is_null);
    let snap_reopened: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(origin, &org, "snapshot-key-set", &()).await;
    assert!(snap_reopened.expect("reopened snap").keys.is_empty());
    let dump4: LogicalDumpResponse = post_org(origin, &org, "logical-dump", &()).await;
    assert!(
        scan_logical_dump(&dump4, "workerd-cut4-after-restart", &targets).is_empty(),
        "cut 4 leaked secret bytes"
    );

    // F10 separately identified DO logical-dump positive control:
    // seed all 3 secret forms (BLOB + TEXT) in a separate positive-control org DO
    // and assert the EXACT SAME logical-dump + scanner detects all 3 forms!
    for (idx, payload) in [
        targets.raw_seed.to_vec(),
        targets.expanded_private_key.clone(),
        targets.pkcs8_seed_form.clone(),
    ]
    .into_iter()
    .enumerate()
    {
        let text_b64 = URL_SAFE_NO_PAD.encode(&payload);
        let _: bool = post_org(
            origin,
            &control_org,
            "seed-positive-control",
            &serde_json::json!({
                "rowId": format!("0195c1e0-0000-7000-8000-00000000990{idx}"),
                "blobPayload": payload,
                "textPayload": text_b64,
            }),
        )
        .await;
    }
    let control_dump: LogicalDumpResponse =
        post_org(origin, &control_org, "logical-dump", &()).await;
    let control_hits = scan_logical_dump(&control_dump, "workerd-positive-control", &targets);
    for form in [
        SecretFormKind::RawSeed,
        SecretFormKind::ExpandedPrivateKey,
        SecretFormKind::Pkcs8SeedForm,
    ] {
        assert!(
            control_hits
                .iter()
                .any(|h| h.form == form && h.location.ends_with(":blob")),
            "DO logical-dump positive control must detect {form:?} in BLOB column"
        );
        assert!(
            control_hits
                .iter()
                .any(|h| h.form == form && h.location.ends_with(":text")),
            "DO logical-dump positive control must detect {form:?} in TEXT column"
        );
    }

    host.close().await;
}
