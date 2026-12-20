//! pq/DEL-01 Review Round 1 F2 regression on the Tokio Central host:
//! an in-flight snapshot or issuance unwrapping a key MUST NOT resurrect a
//! retired or revoked signing handle in `TicketKeyOwnerCache`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_core::ticket_key_custody::{
    STAGE_INTERVAL_MS, TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyLifecycle,
    TicketKeyOwnerCache, WorkspaceGrant, WorkspacePermissions, activate_ticket_signing_key,
    issue_workspace_capability_ticket_with_hooks, read_validated_key_set_snapshot,
    read_validated_key_set_snapshot_with_hook, retire_ticket_signing_key,
    revoke_ticket_signing_key, stage_ticket_signing_key,
};
use collaboration_central_core::ticket_key_envelope::KekDocument;
use collaboration_central_tokio::{
    NativeFleetRegistry, NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap,
    open_tokio_org_store,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, SyncTime};
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use tokio::sync::oneshot;

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const BASE_TIME_MS: i64 = 1_861_920_000_000;

#[derive(Clone)]
struct HeldClock(Arc<AtomicI64>);

impl HeldClock {
    fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }

    fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }
}

impl Clock for HeldClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000007{suffix}\""))
        .expect("valid org id")
}

fn kek_doc_v1() -> KekDocument {
    KekDocument::parse_json(&format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x11_u8; 32]),
    ))
    .expect("valid kek doc")
}

#[tokio::test]
async fn v5_f2_in_flight_snapshot_and_issuance_never_resurrect_revoked_or_retired_cache_entry() {
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("central")).expect("mkdir central");
    let clock = HeldClock::new(BASE_TIME_MS);
    let ids = Arc::new(ClockIds::new(clock.clone()));
    let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
    let keks = Arc::new(kek_doc_v1());
    let ledger = Arc::new(NativeFleetRegistry::open_under_root(
        root.path(),
        clock_arc.clone(),
        ids.clone(),
    ));

    // Case 1 & 2: Paused snapshot (after SQL read, before unwrap/cache insert) vs
    // intervening `revoke` (Case 1, reproducing probe-custody.json) and `retire` (Case 2).
    for (suffix, do_revoke) in [("01", true), ("02", false)] {
        let org = org_id(suffix);
        let store = Arc::new(open_tokio_org_store(
            root.path(),
            &org,
            ledger.clone(),
            clock_arc.clone(),
            ids.clone(),
        ));
        let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());

        let staged = stage_ticket_signing_key(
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
        .expect("stage key");
        assert!(!cache.contains_kid(&staged.kid));

        let (reached_tx, reached_rx) = oneshot::channel::<()>();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let snap_store = store.clone();
        let snap_cache = cache.clone();
        let snap_keks = keks.clone();
        let snap_org = org.clone();
        let snap_task = tokio::spawn(async move {
            read_validated_key_set_snapshot_with_hook(
                snap_store.as_ref(),
                Some(snap_cache.as_ref()),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                snap_keks.as_ref(),
                &snap_org,
                async move {
                    let _ = reached_tx.send(());
                    let _ = release_rx.await;
                },
            )
            .await
        });

        reached_rx.await.expect("snapshot paused after SQL cut");

        // Commit revoke or retire while snapshot is paused before unwrap/insert.
        if do_revoke {
            let revoked = revoke_ticket_signing_key(
                store.as_ref(),
                Some(cache.as_ref()),
                &org,
                &staged.kid,
                &clock,
                ids.as_ref(),
            )
            .await
            .expect("revoke succeeds");
            assert_eq!(revoked.lifecycle, TicketKeyLifecycle::Revoked);
        } else {
            let retired = retire_ticket_signing_key(
                store.as_ref(),
                Some(cache.as_ref()),
                &org,
                &staged.kid,
                &clock,
                ids.as_ref(),
            )
            .await
            .expect("retire succeeds");
            assert_eq!(retired.lifecycle, TicketKeyLifecycle::Retired);
        }
        assert!(
            !cache.contains_kid(&staged.kid),
            "cache must be empty right after invalidation"
        );

        let _ = release_tx.send(());
        let historical = snap_task
            .await
            .expect("snapshot joined")
            .expect("historical cut still validates");
        assert_eq!(historical.derived_keys.len(), 1);
        assert!(
            !cache.contains_kid(&staged.kid),
            "F2: resumed historical snapshot must NOT resurrect evicted handle in owner cache (revoke={do_revoke})"
        );

        let current = read_validated_key_set_snapshot(
            store.as_ref(),
            Some(cache.as_ref()),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            keks.as_ref(),
            &org,
        )
        .await
        .expect("fresh snapshot");
        assert!(current.derived_keys.is_empty());
        assert!(
            !cache.contains_kid(&staged.kid),
            "cache must remain empty after fresh snapshot"
        );

        store.close().await;
    }

    // Case 3: In-flight issuance paused after Phase 1 Reserve (before Phase 2 unwrap)
    // vs intervening revoke -> issuance fails with IssuanceConflict AND never populates cache.
    let org = org_id("03");
    let store = Arc::new(open_tokio_org_store(
        root.path(),
        &org,
        ledger.clone(),
        clock_arc.clone(),
        ids.clone(),
    ));
    let cache = Arc::new(TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new());
    let staged = stage_ticket_signing_key(
        store.as_ref(),
        ledger.as_ref(),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        &keks,
        &org,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("stage key for issuance");
    clock.set(BASE_TIME_MS + STAGE_INTERVAL_MS);
    let _ = activate_ticket_signing_key(store.as_ref(), &org, &staged.kid, &clock, ids.as_ref())
        .await
        .expect("activate key");

    let t_issue = BASE_TIME_MS + STAGE_INTERVAL_MS;
    let claims = TicketIssuanceClaims {
        person_id: "0195c1e0-0000-7000-8000-000000000801"
            .parse()
            .expect("person id"),
        machine_id: "0195c1e0-0000-7000-8000-000000000802"
            .parse()
            .expect("machine id"),
        issued_at_ms: u64::try_from(t_issue).expect("u64"),
        expires_at_ms: u64::try_from(t_issue + 300_000).expect("u64"),
        organization_revision: 1,
        person_revision: 1,
        grants: vec![WorkspaceGrant {
            workspace_id: "0195c1e0-0000-7000-8000-000000000803"
                .parse()
                .expect("workspace id"),
            permissions: WorkspacePermissions::from_byte(0b0000_0011).expect("read+write"),
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }],
    };

    let (reached_tx, reached_rx) = oneshot::channel::<()>();
    let (release_tx, release_rx) = oneshot::channel::<()>();
    let issue_store = store.clone();
    let issue_cache = cache.clone();
    let issue_keks = keks.clone();
    let issue_org = org.clone();
    let issue_clock = clock.clone();
    let issue_ids = ids.clone();
    let issue_task = tokio::spawn(async move {
        issue_workspace_capability_ticket_with_hooks(
            issue_store.as_ref(),
            Some(issue_cache.as_ref()),
            &NativeMlDsa65,
            &NativeSeedKeyWrap,
            issue_keks.as_ref(),
            &issue_org,
            &claims,
            &issue_clock,
            issue_ids.as_ref(),
            async move {
                let _ = reached_tx.send(());
                let _ = release_rx.await;
            },
            async {},
        )
        .await
    });

    reached_rx.await.expect("issuance paused after Reserve");
    let revoked = revoke_ticket_signing_key(
        store.as_ref(),
        Some(cache.as_ref()),
        &org,
        &staged.kid,
        &clock,
        ids.as_ref(),
    )
    .await
    .expect("revoke during issuance");
    assert_eq!(revoked.lifecycle, TicketKeyLifecycle::Revoked);
    assert!(!cache.contains_kid(&staged.kid));

    let _ = release_tx.send(());
    assert_eq!(
        issue_task.await.expect("issue joined").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );
    assert!(
        !cache.contains_kid(&staged.kid),
        "F2: in-flight issuance Phase 2 unwrap must NOT resurrect revoked handle in owner cache"
    );

    store.close().await;
    ledger.close().await;
}
