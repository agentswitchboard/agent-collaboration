//! pq/DEL-01 Step 9 (V7, Dispositions F7 & F8) on the Tokio Central host:
//! key-lifecycle transitions, atomic `central_revocation_log` appends,
//! 3-phase guarded issuance interleavings (a)-(e), injected-clock exact
//! boundaries, fault-injected rollback on reopen, and single-read atomic
//! `(ValidatedTicketKeySet, cut_seq)` snapshot cut across async validation.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{SqlValue, Statement};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, MIN_ISSUANCE_REMAINING_MS, STAGE_INTERVAL_MS, TICKET_SKEW_MS,
    TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyLifecycle, TicketKeyOwnerCache,
    activate_ticket_signing_key, activate_ticket_signing_key_with_fault,
    issue_workspace_capability_ticket_with_hooks, list_revocation_log,
    read_validated_key_set_snapshot, read_validated_key_set_snapshot_with_hook,
    retire_ticket_signing_key, revoke_ticket_signing_key, revoke_ticket_signing_key_with_fault,
    stage_ticket_signing_key, stage_ticket_signing_key_with_fault,
};
use collaboration_central_core::ticket_key_envelope::KekDocument;
use collaboration_central_tokio::{
    NativeKekLedger, NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap,
    open_tokio_org_store,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, MlDsa65Verification as _, SignatureValidity, SyncTime};
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use tokio::sync::oneshot;
use uuid::Uuid;
use workspace_capability_ticket::{
    AuthorityContext, MachineId, OrganizationId as TicketOrgId, PersonId, SignatureCheckOutcome,
    TicketKeyId, WorkspaceGrant, WorkspaceId, WorkspacePermissions, prepare_ticket_verification,
};

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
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
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000003{suffix}\""))
        .expect("org id")
}

fn kek_doc() -> KekDocument {
    let raw = format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("valid kek doc")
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

async fn read_watermark(
    store: &collaboration_central_tokio::ObjectStorage,
    kid: &str,
) -> Option<i64> {
    let out = store
        .read(Statement {
            sql: "SELECT last_issued_expires_at_ms FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(kid.to_owned())],
        })
        .await
        .expect("read watermark");
    match out.rows.first().and_then(|r| r.first()) {
        Some(SqlValue::Integer(v)) => Some(v.get()),
        _ => None,
    }
}

async fn verify_issued_token_with_snapshot(
    token: &str,
    org: &OrganizationId,
    claims: &TicketIssuanceClaims,
    key_set: &workspace_capability_ticket::ValidatedTicketKeySet,
    now_ms: i64,
) {
    let org_uuid = Uuid::parse_str(org.as_str()).expect("org uuid");
    let ctx = AuthorityContext::for_daemon(
        TicketOrgId::from_bytes(*org_uuid.as_bytes()).expect("org"),
        claims.person_id,
        claims.machine_id,
        key_set,
    );
    let pending = prepare_ticket_verification(
        token.as_bytes(),
        &ctx,
        u64::try_from(now_ms).expect("now u64"),
    )
    .expect("ticket passes §1.2 and §1.3 checks");
    let validity = NativeMlDsa65
        .verify_ml_dsa_65(
            pending.public_key(),
            pending.signed_message(),
            pending.signature(),
        )
        .await
        .expect("verify runs");
    assert_eq!(validity, SignatureValidity::Valid);
    let _verified = pending
        .finish(SignatureCheckOutcome::Valid)
        .expect("ticket verifies");
}

#[tokio::test]
async fn v7_interleaving_a_activate_kid2_during_paused_issuance_releases_valid_grace_ticket() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("01");
    let keks = Arc::new(kek_doc());

    let ledger = Arc::new(NativeKekLedger::open_under_root(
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
    let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());

    // Stage kid1, verify exact 10-minute stage interval boundary (F7).
    let staged1 = stage_ticket_signing_key(
        org_store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage kid1");

    // 1 ms before 10 min -> refused.
    clock.set(BASE_MS + STAGE_INTERVAL_MS - 1);
    assert!(matches!(
        activate_ticket_signing_key(org_store.as_ref(), &org, &staged1.kid, &clock, ids.as_ref())
            .await,
        Err(TicketKeyCustodyError::StageIntervalNotElapsed { .. })
    ));

    // At exact 10 min -> succeeds.
    clock.set(BASE_MS + STAGE_INTERVAL_MS);
    let act1 =
        activate_ticket_signing_key(org_store.as_ref(), &org, &staged1.kid, &clock, ids.as_ref())
            .await
            .expect("activate kid1 at exact 10 min");
    assert_eq!(act1.lifecycle, TicketKeyLifecycle::Active);
    assert_eq!(act1.lifecycle_generation, 2);

    // Stage kid2 and advance 10 min so kid2 is eligible to activate.
    let staged2 = stage_ticket_signing_key(
        org_store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage kid2");
    let t_issue = clock.advance(STAGE_INTERVAL_MS);
    let claims = sample_claims(t_issue, t_issue + 180_000);

    // Pause issuance of kid1 between sign (Phase 2) and release (Phase 3), and also witness
    // durable watermark BEFORE signing starts (F7).
    let (reserved_tx, reserved_rx) = oneshot::channel::<()>();
    let (allow_sign_tx, allow_sign_rx) = oneshot::channel::<()>();
    let (signed_tx, signed_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<()>();

    let issue_task = {
        let store = org_store.clone();
        let cache = cache.clone();
        let keks = keks.clone();
        let org = org.clone();
        let claims = claims.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            issue_workspace_capability_ticket_with_hooks(
                store.as_ref(),
                Some(cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &claims,
                &clock,
                ids.as_ref(),
                async move {
                    let _ = reserved_tx.send(());
                    let _ = allow_sign_rx.await;
                },
                async move {
                    let _ = signed_tx.send(());
                    let _ = release_rx.await;
                },
            )
            .await
        })
    };

    // F7: witness committed durable watermark BEFORE signer starts!
    reserved_rx.await.expect("Phase 1 reserved");
    assert_eq!(
        read_watermark(org_store.as_ref(), &staged1.kid).await,
        Some(t_issue + 180_000)
    );
    let _ = allow_sign_tx.send(());

    // Wait until Phase 2 signing completes and issuance pauses before Phase 3 release.
    signed_rx.await.expect("Phase 2 signed");

    // Interleaving (a): activate kid2 -> kid1 transitions Active -> Grace!
    let act2 =
        activate_ticket_signing_key(org_store.as_ref(), &org, &staged2.kid, &clock, ids.as_ref())
            .await
            .expect("activate kid2");
    assert_eq!(
        act2.graced_previous_kid.as_deref(),
        Some(staged1.kid.as_str())
    );

    // Release paused issuance -> allowed under Grace, and ticket verifies under kid1!
    let _ = release_tx.send(());
    let issued = issue_task
        .await
        .expect("join")
        .expect("interleaving (a) releases valid ticket under Grace");
    assert_eq!(issued.kid, staged1.kid);
    assert_eq!(issued.lifecycle_at_release, TicketKeyLifecycle::Grace);

    let snapshot = read_validated_key_set_snapshot(
        org_store.as_ref(),
        Some(cache.as_ref()),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
    )
    .await
    .expect("snapshot");
    verify_issued_token_with_snapshot(&issued.token, &org, &claims, &snapshot.key_set, t_issue)
        .await;

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v7_interleaving_b_emergency_revoke_discards_signature_and_appends_durable_event() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("02");
    let keks = Arc::new(kek_doc());

    let ledger = Arc::new(NativeKekLedger::open_under_root(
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
    let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());

    let staged = stage_ticket_signing_key(
        org_store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage");
    let t_now = clock.advance(STAGE_INTERVAL_MS);
    activate_ticket_signing_key(org_store.as_ref(), &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate");

    let claims = sample_claims(t_now, t_now + 180_000);
    let (signed_tx, signed_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<()>();
    let issue_task = {
        let store = org_store.clone();
        let cache = cache.clone();
        let keks = keks.clone();
        let org = org.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            issue_workspace_capability_ticket_with_hooks(
                store.as_ref(),
                Some(cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &claims,
                &clock,
                ids.as_ref(),
                async {},
                async move {
                    let _ = signed_tx.send(());
                    let _ = release_rx.await;
                },
            )
            .await
        })
    };

    signed_rx.await.expect("paused after sign");
    let revoked = revoke_ticket_signing_key(
        org_store.as_ref(),
        Some(cache.as_ref()),
        &org,
        &staged.kid,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("emergency revoke");
    assert_eq!(revoked.lifecycle, TicketKeyLifecycle::Revoked);

    let _ = release_tx.send(());
    assert_eq!(
        issue_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );

    // Durable TicketKeyRevoked row committed in central_revocation_log.
    let log = list_revocation_log(org_store.as_ref()).await.expect("log");
    assert_eq!(
        log.last().map(|e| &e.event),
        Some(&CentralRevocationEvent::TicketKeyRevoked {
            kid: staged.kid.clone()
        })
    );

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v7_interleavings_c_d_e_watermark_monotonicity_retire_and_60s_deadline_boundaries() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("03");
    let keks = Arc::new(kek_doc());

    let ledger = Arc::new(NativeKekLedger::open_under_root(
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
    let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());

    let staged = stage_ticket_signing_key(
        org_store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage");
    let t0 = clock.advance(STAGE_INTERVAL_MS);
    activate_ticket_signing_key(org_store.as_ref(), &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate");

    // F7: Interleaving (e) — late signing with NO key change at exact 60 s and 1 ms short,
    // ALSO proving max watermark never drops when a longer reservation fails and a shorter succeeds.
    let long_expires = t0 + 300_000;
    let long_claims = sample_claims(t0, long_expires);
    let (s_tx, s_rx) = oneshot::channel::<()>();
    let (r_tx, r_rx) = oneshot::channel::<()>();
    let late_task = {
        let store = org_store.clone();
        let cache = cache.clone();
        let keks = keks.clone();
        let org = org.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            issue_workspace_capability_ticket_with_hooks(
                store.as_ref(),
                Some(cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &long_claims,
                &clock,
                ids.as_ref(),
                async {},
                async move {
                    let _ = s_tx.send(());
                    let _ = r_rx.await;
                },
            )
            .await
        })
    };
    s_rx.await.expect("paused");
    // 1 ms short of 60 s remaining -> IssuanceExpired!
    clock.set(long_expires - MIN_ISSUANCE_REMAINING_MS + 1);
    let _ = r_tx.send(());
    assert_eq!(
        late_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceExpired
    );
    assert_eq!(
        read_watermark(org_store.as_ref(), &staged.kid).await,
        Some(long_expires)
    );

    // Shorter attempt at exact 60 s remaining succeeds AND watermark does NOT drop!
    let t_short_now = t0 + 10_000;
    let short_expires = t_short_now + 120_000;
    clock.set(t_short_now);
    let short_claims = sample_claims(t_short_now, short_expires);
    let (s2_tx, s2_rx) = oneshot::channel::<()>();
    let (r2_tx, r2_rx) = oneshot::channel::<()>();
    let exact_60s_task = {
        let store = org_store.clone();
        let cache = cache.clone();
        let keks = keks.clone();
        let org = org.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            issue_workspace_capability_ticket_with_hooks(
                store.as_ref(),
                Some(cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &short_claims,
                &clock,
                ids.as_ref(),
                async {},
                async move {
                    let _ = s2_tx.send(());
                    let _ = r2_rx.await;
                },
            )
            .await
        })
    };
    s2_rx.await.expect("paused");
    // Exact 60 s remaining -> ALLOWED!
    clock.set(short_expires - MIN_ISSUANCE_REMAINING_MS);
    let _ = r2_tx.send(());
    let issued_60s = exact_60s_task
        .await
        .expect("join")
        .expect("exact 60s remaining allowed");
    assert_eq!(issued_60s.kid, staged.kid);
    assert_eq!(
        read_watermark(org_store.as_ref(), &staged.kid).await,
        Some(long_expires),
        "durable max watermark must never drop on a shorter issuance"
    );

    // Interleavings (c) and (d): pause another issuance, attempt retire at exact watermark + SKEW
    // (refused), advance 1 ms past cutoff -> retire succeeds & paused signature discarded.
    clock.set(t_short_now);
    let paused_claims = sample_claims(t_short_now, t_short_now + 150_000);
    let (s3_tx, s3_rx) = oneshot::channel::<()>();
    let (r3_tx, r3_rx) = oneshot::channel::<()>();
    let paused_task = {
        let store = org_store.clone();
        let cache = cache.clone();
        let keks = keks.clone();
        let org = org.clone();
        let clock = clock.clone();
        let ids = ids.clone();
        tokio::spawn(async move {
            issue_workspace_capability_ticket_with_hooks(
                store.as_ref(),
                Some(cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &paused_claims,
                &clock,
                ids.as_ref(),
                async {},
                async move {
                    let _ = s3_tx.send(());
                    let _ = r3_rx.await;
                },
            )
            .await
        })
    };
    s3_rx.await.expect("paused");

    // (c) At exact watermark + SKEW -> retire refused!
    clock.set(long_expires + TICKET_SKEW_MS);
    assert!(matches!(
        retire_ticket_signing_key(
            org_store.as_ref(),
            Some(cache.as_ref()),
            &org,
            &staged.kid,
            &clock,
            ids.as_ref(),
        )
        .await,
        Err(TicketKeyCustodyError::RetireWindowNotElapsed { .. })
    ));

    // (d) 1 ms past watermark + SKEW -> retire succeeds, paused signature discarded!
    clock.set(long_expires + TICKET_SKEW_MS + 1);
    let retired = retire_ticket_signing_key(
        org_store.as_ref(),
        Some(cache.as_ref()),
        &org,
        &staged.kid,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("retire succeeds at watermark + SKEW + 1 ms");
    assert_eq!(retired.lifecycle, TicketKeyLifecycle::Retired);

    let _ = r3_tx.send(());
    assert_eq!(
        paused_task.await.expect("join").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );

    let log = list_revocation_log(org_store.as_ref()).await.expect("log");
    assert_eq!(
        log.last().map(|e| &e.event),
        Some(&CentralRevocationEvent::TicketKeyRetired {
            kid: staged.kid.clone()
        })
    );

    org_store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v7_f8_atomic_lifecycle_fault_rollback_on_reopen_and_single_read_snapshot_cut() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("04");
    let keks = Arc::new(kek_doc());

    let ledger = Arc::new(NativeKekLedger::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));
    {
        let store = open_tokio_org_store(
            root.path(),
            &org,
            ledger.clone(),
            clock_arc.clone(),
            ids.clone(),
        );

        // F8 fault injection on stage log append -> rolls back entire tx.
        assert_eq!(
            stage_ticket_signing_key_with_fault(
                &store,
                ledger.as_ref(),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                &clock,
                ids.as_ref(),
                true,
            )
            .await
            .unwrap_err(),
            TicketKeyCustodyError::TransactionRolledBack
        );
        store.close().await;
    }

    // Reopen from disk and confirm zero partial write on stage fault.
    let store = Arc::new(open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let keys_after_fault = store
        .read(Statement {
            sql: "SELECT COUNT(*) FROM ticket_signing_keys",
            args: Vec::new(),
        })
        .await
        .expect("count keys");
    assert_eq!(
        keys_after_fault.rows.first().and_then(|r| r.first()),
        Some(&SqlValue::Integer(
            central_storage::SafeInteger::new(0).expect("0")
        ))
    );
    assert!(
        list_revocation_log(store.as_ref())
            .await
            .expect("log")
            .is_empty()
    );

    // Now stage kid1 cleanly, inject fault on activate, verify zero partial write on reopen.
    let staged1 = stage_ticket_signing_key(
        store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage kid1");
    clock.advance(STAGE_INTERVAL_MS);
    assert_eq!(
        activate_ticket_signing_key_with_fault(
            store.as_ref(),
            &org,
            &staged1.kid,
            &clock,
            ids.as_ref(),
            true,
        )
        .await
        .unwrap_err(),
        TicketKeyCustodyError::TransactionRolledBack
    );
    // Also inject fault on revoke -> rolls back.
    assert_eq!(
        revoke_ticket_signing_key_with_fault::<_, NativeMlDsa65SigningKey, _, _>(
            store.as_ref(),
            None,
            &org,
            &staged1.kid,
            &clock,
            ids.as_ref(),
            true,
        )
        .await
        .unwrap_err(),
        TicketKeyCustodyError::TransactionRolledBack
    );
    store.close().await;

    // Reopen and confirm kid1 is still 'staged' at generation 1 with only 1 log entry.
    let store = Arc::new(open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let row = store
        .read(Statement {
            sql: "SELECT lifecycle, lifecycle_generation FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(staged1.kid.clone())],
        })
        .await
        .expect("read kid1");
    assert_eq!(
        row.rows.first(),
        Some(&vec![
            SqlValue::Text("staged".to_owned()),
            SqlValue::Integer(central_storage::SafeInteger::new(1).expect("1")),
        ])
    );
    let log_after_reopen = list_revocation_log(store.as_ref()).await.expect("log");
    assert_eq!(log_after_reopen.len(), 1);
    assert_eq!(log_after_reopen[0].seq, staged1.log_seq);

    // F8 atomic snapshot cut: commit kid_before before snapshot read, pause snapshot after
    // single SQL read & during async validation, commit kid_after, confirm snapshot at cut_seq
    // reflects kid_before and NOT kid_after!
    let staged_before = stage_ticket_signing_key(
        store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage kid_before");

    let (read_done_tx, read_done_rx) = oneshot::channel::<()>();
    let (resume_val_tx, resume_val_rx) = oneshot::channel::<()>();
    let snapshot_task = {
        let store = store.clone();
        let keks = keks.clone();
        let org = org.clone();
        tokio::spawn(async move {
            read_validated_key_set_snapshot_with_hook(
                store.as_ref(),
                None,
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                keks.as_ref(),
                &org,
                async move {
                    let _ = read_done_tx.send(());
                    let _ = resume_val_rx.await;
                },
            )
            .await
        })
    };

    read_done_rx.await.expect("snapshot SQL read completed");
    let staged_after = stage_ticket_signing_key(
        store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage kid_after during async validation");
    assert_eq!(staged_after.log_seq, staged_before.log_seq + 1);

    let _ = resume_val_tx.send(());
    let snap = snapshot_task.await.expect("join").expect("snapshot");
    assert_eq!(snap.cut_seq, staged_before.log_seq);
    assert_eq!(
        snap.key_set.generation(),
        u64::try_from(staged_before.log_seq).expect("u64")
    );
    let kid_before_typed =
        TicketKeyId::from_bytes(*Uuid::parse_str(&staged_before.kid).expect("u").as_bytes())
            .expect("kid");
    let kid_after_typed =
        TicketKeyId::from_bytes(*Uuid::parse_str(&staged_after.kid).expect("u").as_bytes())
            .expect("kid");
    assert!(snap.key_set.get(kid_before_typed).is_some());
    assert!(snap.key_set.get(kid_after_typed).is_none());

    // Subsequent snapshot sees both at staged_after.log_seq.
    let snap2 = read_validated_key_set_snapshot(
        store.as_ref(),
        None,
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
    )
    .await
    .expect("snapshot 2");
    assert_eq!(snap2.cut_seq, staged_after.log_seq);
    assert!(snap2.key_set.get(kid_before_typed).is_some());
    assert!(snap2.key_set.get(kid_after_typed).is_some());

    store.close().await;
    ledger.close().await;
}

#[tokio::test]
async fn v7_phase3_release_contention_samples_clock_inside_serialized_transaction() {
    use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, StatementBatch};

    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir");
    let clock = HeldClock::new(BASE_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let org = org_id("05");
    let keks = Arc::new(kek_doc());

    let ledger = Arc::new(NativeKekLedger::open_under_root(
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
    let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());

    let staged = stage_ticket_signing_key(
        org_store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks.as_ref(),
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage");
    let t0 = clock.advance(STAGE_INTERVAL_MS);
    activate_ticket_signing_key(org_store.as_ref(), &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate");

    // 1. Contention + positive control: Phase 3 enters while clock == expires_at - 60_000 (valid!),
    //    blocks on ObjectStorage::batch_order behind a held BEGIN IMMEDIATE transaction.
    //    Advancing clock +1 ms while queued -> IssuanceExpired; keeping exact 60_000 -> succeeds.
    let expires_at = t0 + 180_000;
    let claims = sample_claims(t0, expires_at);
    for (advance_by_ms, expect_ok) in [(1i64, false), (0i64, true)] {
        clock.set(t0);
        let (signed_tx, signed_rx) = oneshot::channel::<()>();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let issue_task = {
            let (store, cache, keks, org, clock, ids, claims) = (
                org_store.clone(),
                cache.clone(),
                keks.clone(),
                org.clone(),
                clock.clone(),
                ids.clone(),
                claims.clone(),
            );
            tokio::spawn(async move {
                issue_workspace_capability_ticket_with_hooks(
                    store.as_ref(),
                    Some(cache.as_ref()),
                    &NativeMlDsa65,
                    &NativeSeedKeyWrap,
                    keks.as_ref(),
                    &org,
                    &claims,
                    &clock,
                    ids.as_ref(),
                    async {},
                    async move {
                        let _ = signed_tx.send(());
                        let _ = release_rx.await;
                    },
                )
                .await
            })
        };
        signed_rx.await.expect("Phase 2 signed");

        // Set clock to exact valid boundary (60_000 ms remaining) BEFORE Phase 3 enters.
        clock.set(expires_at - MIN_ISSUANCE_REMAINING_MS);

        // Hold ObjectStorage's serialized batch_order + BEGIN IMMEDIATE transaction open.
        let mut held = org_store.hold_before_store_commit();
        let contender = {
            let store = org_store.clone();
            let kid = staged.kid.clone();
            tokio::spawn(async move {
                store
                    .run_batch(StatementBatch {
                        statements: vec![GuardedStatement {
                            statement: Statement {
                                sql: "UPDATE ticket_signing_keys SET updated_at = updated_at WHERE id = ?",
                                args: vec![SqlValue::Text(kid)],
                            },
                            expect: RowExpectation::Exactly(1),
                        }],
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await
            })
        };
        held.until_held().await;

        // Release Phase 2->3 hook so Phase 3 calls run_serialized and queues on batch_order.
        let _ = release_tx.send(());
        org_store.until_batch_waiting().await;

        if advance_by_ms != 0 {
            clock.set(expires_at - MIN_ISSUANCE_REMAINING_MS + advance_by_ms);
        }
        held.release();
        contender
            .await
            .expect("contender joined")
            .expect("contender committed");

        let res = issue_task.await.expect("issue joined");
        if expect_ok {
            assert_eq!(
                res.expect("exact 60s remaining after contention succeeds")
                    .kid,
                staged.kid
            );
        } else {
            assert_eq!(
                res.unwrap_err(),
                TicketKeyCustodyError::IssuanceExpired,
                "Phase 3 must sample injected clock inside serialized transaction after contention"
            );
        }
    }

    org_store.close().await;
    ledger.close().await;
}
