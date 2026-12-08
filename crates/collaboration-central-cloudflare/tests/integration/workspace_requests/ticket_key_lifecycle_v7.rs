//! pq/DEL-01 Step 9 (V7, Dispositions F7 & F8) on real local `workerd`:
//! key-lifecycle transitions, atomic `central_revocation_log` appends,
//! 3-phase guarded issuance interleavings (a)-(e), injected-clock exact
//! boundaries, fault-injected rollback on reopen, and single-read atomic
//! `(ValidatedTicketKeySet, cut_seq)` snapshot cut across async validation.

use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::StoreFailure;
use collaboration_central_core::org_kek_fence::{OrgFloorState, OrgKekFenceError};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, CentralRevocationLogEntry, KeyLifecycleTransitionReceipt,
    MIN_ISSUANCE_REMAINING_MS, STAGE_INTERVAL_MS, TICKET_SKEW_MS, TicketKeyCustodyError,
    TicketKeyLifecycle,
};
use collaboration_central_tokio::NativeMlDsa65;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{MlDsa65Verification as _, SignatureValidity};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicI64};
use uuid::Uuid;
use workspace_capability_ticket::{
    AuthorityContext, KeyAlgorithm, KeyPurpose, KeyValidationStatus, MachineId,
    OrganizationId as TicketOrgId, PersonId, SignatureCheckOutcome, TicketKeyEntry, TicketKeyId,
    ValidatedTicketKeySet, prepare_ticket_verification,
};

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const BASE_MS: i64 = 1_861_920_000_000;
const PERSON_ID: &str = "0195c1e0-0000-7000-8000-000000000901";
const MACHINE_ID: &str = "0195c1e0-0000-7000-8000-000000000902";
const WORKSPACE_ID: &str = "0195c1e0-0000-7000-8000-000000000903";

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000004{suffix}\""))
        .expect("org id")
}

fn kek_doc_json() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedKeyJson {
    kid: String,
    #[expect(dead_code, reason = "present on wire")]
    kek_id: String,
    #[expect(dead_code, reason = "present on wire")]
    derived_public_key_bytes: Vec<u8>,
    log_seq: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssuedTicketJson {
    token: String,
    kid: String,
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
    cut_seq: i64,
    key_set_generation: u64,
    keys: Vec<SnapshotKeyJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeySummaryRow {
    kid: String,
    #[expect(dead_code, reason = "present on wire")]
    kek_id: Option<String>,
    lifecycle: String,
    lifecycle_generation: i64,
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

async fn set_clock(origin: &str, org: &OrganizationId, unix_millis: i64) {
    let _: bool = post_org(
        origin,
        org,
        "set-clock",
        &serde_json::json!({ "unixMillis": unix_millis }),
    )
    .await;
}

async fn setup_org(origin: &str, org: &OrganizationId) {
    let _: bool = post_ledger(
        origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_MS }),
    )
    .await;
    set_clock(origin, org, BASE_MS).await;
    let _: bool = post_org(
        origin,
        org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": kek_doc_json() }),
    )
    .await;
    let floor: Result<OrgFloorState, OrgKekFenceError> =
        post_org(origin, org, "sync-floor", &()).await;
    floor.expect("sync floor");
}

fn build_key_set_from_snapshot(snap: &SnapshotResponseJson) -> ValidatedTicketKeySet {
    let entries: Vec<_> = snap
        .keys
        .iter()
        .map(|k| TicketKeyEntry {
            kid: TicketKeyId::from_bytes(*Uuid::parse_str(&k.kid).expect("kid").as_bytes())
                .expect("kid v7"),
            algorithm: KeyAlgorithm::MlDsa65,
            purpose: KeyPurpose::WorkspaceCapabilityTicket,
            state: k.lifecycle.to_ticket_key_state(),
            public_key: k.derived_public_key_bytes.clone(),
            validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
        })
        .collect();
    ValidatedTicketKeySet::try_new(snap.key_set_generation, entries).expect("valid key set")
}

async fn verify_workerd_ticket_on_tokio(
    token: &str,
    org: &OrganizationId,
    snap: &SnapshotResponseJson,
    now_ms: i64,
) {
    let key_set = build_key_set_from_snapshot(snap);
    let org_typed =
        TicketOrgId::from_bytes(*Uuid::parse_str(org.as_str()).expect("org").as_bytes())
            .expect("org");
    let person_typed =
        PersonId::from_bytes(*Uuid::parse_str(PERSON_ID).expect("person").as_bytes())
            .expect("person");
    let machine_typed =
        MachineId::from_bytes(*Uuid::parse_str(MACHINE_ID).expect("machine").as_bytes())
            .expect("machine");
    let ctx = AuthorityContext::for_daemon(org_typed, person_typed, machine_typed, &key_set);
    let pending =
        prepare_ticket_verification(token.as_bytes(), &ctx, u64::try_from(now_ms).expect("u64"))
            .expect("workerd ticket passes §1.2 and §1.3 checks");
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
        .expect("workerd ticket verifies on Tokio");
}

#[tokio::test]
async fn v7_workerd_interleaving_a_activate_kid2_during_paused_issuance_and_10min_boundary() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();
    let org = org_id("01");
    setup_org(&origin, &org).await;

    // Stage kid1 and verify exact 10-minute stage interval boundary.
    let staged1: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged1 = staged1.expect("stage kid1");

    set_clock(&origin, &org, BASE_MS + STAGE_INTERVAL_MS - 1).await;
    let too_early: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged1.kid }),
    )
    .await;
    assert!(matches!(
        too_early,
        Err(TicketKeyCustodyError::StageIntervalNotElapsed { .. })
    ));

    set_clock(&origin, &org, BASE_MS + STAGE_INTERVAL_MS).await;
    let act1: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged1.kid }),
    )
    .await;
    assert_eq!(
        act1.expect("activate at 10m").lifecycle,
        TicketKeyLifecycle::Active
    );

    // Stage kid2 and advance 10 min.
    let staged2: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged2 = staged2.expect("stage kid2");
    let t_issue = BASE_MS + 2 * STAGE_INTERVAL_MS;
    set_clock(&origin, &org, t_issue).await;

    // Arm BOTH reserve (before sign) and signRelease pauses (F7 + V7(a)).
    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;
    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;

    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let issue_task = tokio::spawn(async move {
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_issue,
                "expiresAtMs": t_issue + 180_000,
            }),
        )
        .await
    });

    // F7: witness committed durable watermark BEFORE signer starts!
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;
    let watermark: Option<i64> = post_org(
        &origin,
        &org,
        "read-watermark",
        &serde_json::json!({ "kid": staged1.kid }),
    )
    .await;
    assert_eq!(watermark, Some(t_issue + 180_000));
    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;

    // Wait until Phase 2 signing finishes and issuance pauses before Phase 3 release.
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;

    // Activate kid2 -> kid1 moves Active -> Grace.
    let act2: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged2.kid }),
    )
    .await;
    assert_eq!(
        act2.expect("activate kid2").graced_previous_kid.as_deref(),
        Some(staged1.kid.as_str())
    );

    // Release -> valid Grace ticket returned, verified by Tokio/shared Rust verifier!
    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let issued = issue_task
        .await
        .expect("join")
        .expect("Grace ticket released");
    assert_eq!(issued.kid, staged1.kid);
    assert_eq!(issued.lifecycle_at_release, TicketKeyLifecycle::Grace);

    let snap: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(&origin, &org, "snapshot-key-set", &()).await;
    let snap = snap.expect("snapshot");
    verify_workerd_ticket_on_tokio(&issued.token, &org, &snap, t_issue).await;

    host.close().await;
}

#[tokio::test]
async fn v7_workerd_interleaving_b_emergency_revoke_discards_signature() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();
    let org = org_id("02");
    setup_org(&origin, &org).await;

    let staged: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged = staged.expect("stage");
    let t_now = BASE_MS + STAGE_INTERVAL_MS;
    set_clock(&origin, &org, t_now).await;
    let _: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;

    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let issue_task = tokio::spawn(async move {
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_now,
                "expiresAtMs": t_now + 180_000,
            }),
        )
        .await
    });

    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let rev: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "revoke-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;
    assert_eq!(rev.expect("revoke").lifecycle, TicketKeyLifecycle::Revoked);

    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    assert_eq!(
        issue_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );

    let log: Result<Vec<CentralRevocationLogEntry>, StoreFailure> =
        post_org(&origin, &org, "list-revocation-log", &()).await;
    let log = log.expect("log");
    assert_eq!(
        log.last().map(|e| &e.event),
        Some(&CentralRevocationEvent::TicketKeyRevoked {
            kid: staged.kid.clone()
        })
    );

    host.close().await;
}

#[tokio::test]
async fn v7_workerd_interleavings_c_d_e_watermark_retire_and_60s_boundaries() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();
    let org = org_id("03");
    setup_org(&origin, &org).await;

    let staged: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged = staged.expect("stage");
    let t0 = BASE_MS + STAGE_INTERVAL_MS;
    set_clock(&origin, &org, t0).await;
    let _: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;

    // (e) Late signing: 1 ms short of 60 s remaining -> IssuanceExpired; watermark stays at long_expires.
    let long_expires = t0 + 300_000;
    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let late_task = tokio::spawn(async move {
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t0,
                "expiresAtMs": long_expires,
            }),
        )
        .await
    });
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    set_clock(&origin, &org, long_expires - MIN_ISSUANCE_REMAINING_MS + 1).await;
    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    assert_eq!(
        late_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceExpired
    );

    // Exact 60 s remaining on a shorter attempt -> allowed, and watermark does NOT drop!
    let t_short = t0 + 10_000;
    let short_expires = t_short + 120_000;
    set_clock(&origin, &org, t_short).await;
    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let exact_60s = tokio::spawn(async move {
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_short,
                "expiresAtMs": short_expires,
            }),
        )
        .await
    });
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    set_clock(&origin, &org, short_expires - MIN_ISSUANCE_REMAINING_MS).await;
    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    assert_eq!(
        exact_60s.await.expect("join").expect("60s exact").kid,
        staged.kid
    );
    let watermark: Option<i64> = post_org(
        &origin,
        &org,
        "read-watermark",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;
    assert_eq!(watermark, Some(long_expires));

    // (c) & (d): paused issuance -> retire refused at watermark + SKEW, succeeds at +1 ms, paused sig discarded.
    set_clock(&origin, &org, t_short).await;
    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let paused_task = tokio::spawn(async move {
        post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": t_short,
                "expiresAtMs": t_short + 150_000,
            }),
        )
        .await
    });
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;

    // (c) Exact equality -> refused.
    set_clock(&origin, &org, long_expires + TICKET_SKEW_MS).await;
    let refuse_retire: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "retire-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;
    assert!(matches!(
        refuse_retire,
        Err(TicketKeyCustodyError::RetireWindowNotElapsed { .. })
    ));

    // (d) +1 ms past cutoff -> retire succeeds, paused signature discarded!
    set_clock(&origin, &org, long_expires + TICKET_SKEW_MS + 1).await;
    let retired: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "retire-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await;
    assert_eq!(
        retired.expect("retire at cutoff + 1ms").lifecycle,
        TicketKeyLifecycle::Retired
    );

    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "signRelease" }),
    )
    .await;
    assert_eq!(
        paused_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );

    host.close().await;
}

#[tokio::test]
async fn v7_workerd_f8_atomic_fault_rollback_across_restart_and_single_read_snapshot_cut() {
    use std::os::unix::fs::PermissionsExt as _;

    let persistence = tempfile::TempDir::new().expect("persistence dir");
    std::fs::set_permissions(persistence.path(), std::fs::Permissions::from_mode(0o700))
        .expect("0700 persistence dir");
    let org = org_id("04");

    // 1. Fault-injected stage rolls back cleanly; verify across real workerd restart!
    {
        let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
        let host = WorkerdHost::open_with_persistence(clock, persistence.path())
            .await
            .unwrap();
        let origin = host.public_origin();
        setup_org(origin, &org).await;

        let faulted: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
            origin,
            &org,
            "stage-key",
            &serde_json::json!({ "injectFault": true }),
        )
        .await;
        assert_eq!(
            faulted.unwrap_err(),
            TicketKeyCustodyError::TransactionRolledBack
        );
        host.close().await;
    }

    // Reopen fresh workerd on same persistence dir -> zero partial write!
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open_with_persistence(clock, persistence.path())
        .await
        .unwrap();
    let origin = host.public_origin().to_owned();
    setup_org(&origin, &org).await;

    let keys_after_fault: Vec<KeySummaryRow> = post_org(&origin, &org, "list-keys", &()).await;
    assert!(keys_after_fault.is_empty());
    let log_after_fault: Result<Vec<CentralRevocationLogEntry>, StoreFailure> =
        post_org(&origin, &org, "list-revocation-log", &()).await;
    assert!(log_after_fault.expect("log").is_empty());

    // 2. Stage kid1 cleanly, inject fault on activate -> zero partial write.
    let staged1: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged1 = staged1.expect("stage kid1");
    set_clock(&origin, &org, BASE_MS + STAGE_INTERVAL_MS).await;
    let act_fault: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged1.kid, "injectFault": true }),
    )
    .await;
    assert_eq!(
        act_fault.unwrap_err(),
        TicketKeyCustodyError::TransactionRolledBack
    );
    let keys_still_staged: Vec<KeySummaryRow> = post_org(&origin, &org, "list-keys", &()).await;
    assert_eq!(keys_still_staged.len(), 1);
    assert_eq!(keys_still_staged[0].kid, staged1.kid);
    assert_eq!(keys_still_staged[0].lifecycle, "staged");
    assert_eq!(keys_still_staged[0].lifecycle_generation, 1);

    // 3. F8 single-read atomic snapshot cut across async validation.
    let staged_before: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged_before = staged_before.expect("stage kid_before");

    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "snapshot" }),
    )
    .await;
    let origin_bg = origin.clone();
    let org_bg = org.clone();
    let snap_task = tokio::spawn(async move {
        post_org::<Result<SnapshotResponseJson, TicketKeyCustodyError>>(
            &origin_bg,
            &org_bg,
            "snapshot-key-set",
            &(),
        )
        .await
    });

    // Wait until snapshot completed its single SQL read and paused before async validation.
    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "snapshot" }),
    )
    .await;

    // Commit kid_after while snapshot is in async validation.
    let staged_after: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let staged_after = staged_after.expect("stage kid_after");
    assert_eq!(staged_after.log_seq, staged_before.log_seq + 1);

    // Release snapshot -> reflects cut_seq == staged_before.log_seq (contains kid_before, NOT kid_after).
    let _: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "snapshot" }),
    )
    .await;
    let snap = snap_task.await.expect("join").expect("snapshot");
    assert_eq!(snap.cut_seq, staged_before.log_seq);
    assert!(snap.keys.iter().any(|k| k.kid == staged_before.kid));
    assert!(!snap.keys.iter().any(|k| k.kid == staged_after.kid));

    // Subsequent snapshot reflects staged_after.log_seq with both keys.
    let snap2: Result<SnapshotResponseJson, TicketKeyCustodyError> =
        post_org(&origin, &org, "snapshot-key-set", &()).await;
    let snap2 = snap2.expect("snapshot 2");
    assert_eq!(snap2.cut_seq, staged_after.log_seq);
    assert!(snap2.keys.iter().any(|k| k.kid == staged_before.kid));
    assert!(snap2.keys.iter().any(|k| k.kid == staged_after.kid));

    host.close().await;
}

#[tokio::test]
async fn v7_workerd_phase3_release_contention_samples_clock_inside_serialized_transaction() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();
    let org = org_id("05");

    let _: bool = post_ledger(
        &origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_MS }),
    )
    .await;
    set_clock(&origin, &org, BASE_MS).await;
    let _: bool = post_org(
        &origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": kek_doc_json() }),
    )
    .await;

    let staged = post_org::<Result<StagedKeyJson, TicketKeyCustodyError>>(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await
    .expect("stage");
    let t0 = BASE_MS + STAGE_INTERVAL_MS;
    set_clock(&origin, &org, t0).await;
    let _ = post_org::<Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>>(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": staged.kid }),
    )
    .await
    .expect("activate");

    let expires_at = t0 + 180_000;
    for (advance_by_ms, expect_ok) in [(1i64, false), (0i64, true)] {
        set_clock(&origin, &org, t0).await;
        let _: bool = post_org(
            &origin,
            &org,
            "arm-pause",
            &serde_json::json!({ "slot": "signRelease" }),
        )
        .await;
        let (origin_bg, org_bg) = (origin.clone(), org.clone());
        let issue_task = tokio::spawn(async move {
            post_org::<Result<IssuedTicketJson, TicketKeyCustodyError>>(
                &origin_bg,
                &org_bg,
                "issue-ticket",
                &serde_json::json!({
                    "personId": PERSON_ID,
                    "machineId": MACHINE_ID,
                    "workspaceId": WORKSPACE_ID,
                    "issuedAtMs": t0,
                    "expiresAtMs": expires_at,
                }),
            )
            .await
        });
        let _: bool = post_org(
            &origin,
            &org,
            "wait-paused",
            &serde_json::json!({ "slot": "signRelease" }),
        )
        .await;

        // Set clock to exact valid boundary (60_000 ms remaining) BEFORE Phase 3 enters.
        set_clock(&origin, &org, expires_at - MIN_ISSUANCE_REMAINING_MS).await;

        // Acquire & hold CentralObject's serialized custody transaction gate.
        let _: bool = post_org(
            &origin,
            &org,
            "arm-pause",
            &serde_json::json!({ "slot": "txHold" }),
        )
        .await;
        let (origin_hold, org_hold) = (origin.clone(), org.clone());
        let hold_task =
            tokio::spawn(
                async move { post_org::<bool>(&origin_hold, &org_hold, "hold-tx", &()).await },
            );
        let _: bool = post_org(
            &origin,
            &org,
            "wait-paused",
            &serde_json::json!({ "slot": "txHold" }),
        )
        .await;

        // Release signRelease so Phase 3 enters run_serialized and queues behind hold-tx.
        let _: bool = post_org(
            &origin,
            &org,
            "release-pause",
            &serde_json::json!({ "slot": "signRelease" }),
        )
        .await;
        assert!(
            !issue_task.is_finished(),
            "Phase 3 must remain queued behind held serialized gate"
        );

        if advance_by_ms != 0 {
            // Advance clock to 59_999 ms remaining AFTER Phase 3 has queued!
            set_clock(
                &origin,
                &org,
                expires_at - MIN_ISSUANCE_REMAINING_MS + advance_by_ms,
            )
            .await;
        }
        let _: bool = post_org(
            &origin,
            &org,
            "release-pause",
            &serde_json::json!({ "slot": "txHold" }),
        )
        .await;
        assert!(hold_task.await.expect("hold joined"));

        let res = issue_task.await.expect("issue joined");
        if expect_ok {
            assert_eq!(
                res.expect("exact 60s remaining after workerd contention succeeds")
                    .kid,
                staged.kid
            );
        } else {
            assert_eq!(
                res.unwrap_err(),
                TicketKeyCustodyError::IssuanceExpired,
                "workerd Phase 3 must sample injected clock inside serialized DO transaction"
            );
        }
    }

    host.close().await;
}
