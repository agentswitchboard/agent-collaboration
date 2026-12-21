//! pq/DEL-01 Tier 3 stateful generated Hegel integration PBT over real SQLite +
//! Tokio (`ObjectStorage` + `central_migrator()` + `fleet_registry_floor_sync_hook`), real
//! `<root>/kek_ledger.sqlite` (`NativeFleetRegistry`), real `NativeMlDsa65` &
//! `NativeSeedKeyWrap`, real `TicketKeyOwnerCache`, and one deterministic
//! injected `Clock`, checked against an independent in-memory reference oracle.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{SqlValue, Statement};
use collaboration_central_core::kek_ledger::{KekLedgerError, KekLedgerPort};
use collaboration_central_core::org_kek_fence::{
    inspect_org_rotation_witness, install_org_commit_floor, read_org_floor_state,
    rewrap_org_signing_keys,
};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, MachineId, PersonId, STAGE_INTERVAL_MS, TICKET_SKEW_MS,
    TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyLifecycle, TicketKeyOwnerCache,
    TicketWorkspaceId, WorkspaceGrant, WorkspacePermissions, activate_ticket_signing_key,
    issue_workspace_capability_ticket, list_revocation_log, read_validated_key_set_snapshot,
    retire_ticket_signing_key, revoke_ticket_signing_key, stage_ticket_signing_key,
    stage_ticket_signing_key_with_fault,
};
use collaboration_central_core::ticket_key_envelope::{KekDocument, KekId};
use collaboration_central_tokio::{
    NativeFleetRegistry, NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap, ObjectStorage,
    open_tokio_org_store,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{
    Clock, MlDsa65PublicKey, MlDsa65Verification, SignatureValidity, SyncTime,
};
use hegel::generators as gs;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use uuid::Uuid;
use workspace_capability_ticket::{
    AuthorityContext, KeyAlgorithm, KeyPurpose, KeyValidationStatus, OrganizationId as TicketOrgId,
    SignatureCheckOutcome, TicketKeyEntry, TicketKeyId, ValidatedTicketKeySet, verify_ticket_with,
};

#[path = "ticket_custody_oracle.rs"]
mod oracle;
use oracle::*;

#[test]
fn ticket_custody_stateful_pbt_matches_independent_oracle_over_real_sqlite_and_tokio() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build current-thread runtime");

    let mut reached = BTreeMap::from([
        ("staged_ok", 0_usize),
        ("stage_fault_rolled_back", 0),
        ("stale_kek_refused", 0),
        ("activate_too_early_refused", 0),
        ("activate_ok", 0),
        ("issue_ok", 0),
        ("retire_too_early_refused", 0),
        ("retire_ok", 0),
        ("revoke_ok", 0),
        ("rewrap_ok", 0),
        ("reopen_synced", 0),
    ]);

    let keks_v1 = kek_doc_phase1();
    let keks_v2 = kek_doc_phase2();
    let old_kek_id = KekId::parse(KEK_ID_1).expect("kek1");

    hegel::Hegel::new(|tc| {
        let root = TempDir::new().expect("tempdir");
        fs::create_dir_all(root.path().join("central")).expect("mkdir central");
        let org: OrganizationId =
            serde_json::from_str("\"0195c1e0-0000-7000-8000-000000002001\"").expect("org id");
        let ticket_org =
            TicketOrgId::from_bytes(*Uuid::parse_str(org.as_str()).expect("org uuid").as_bytes())
                .expect("ticket org");

        let clock = HeldClock::new(BASE_TIME_MS);
        let clock_arc: Arc<dyn Clock> = Arc::new(clock.clone());
        let ids = Arc::new(ClockIds::new(clock.clone()));
        let ledger = Arc::new(NativeFleetRegistry::open_under_root(
            root.path(),
            clock_arc.clone(),
            ids.clone(),
        ));
        let mut store = open_tokio_org_store(
            root.path(),
            &org,
            ledger.clone(),
            clock_arc.clone(),
            ids.clone(),
        );
        let mut cache = TicketKeyOwnerCache::<NativeMlDsa65SigningKey>::new();
        let mut oracle = CustodyOracle::new(BASE_TIME_MS);

        let steps = tc.draw(gs::integers::<usize>().min_value(24).max_value(32));
        for _step in 0..steps {
            let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(17));
            let active_keks = if oracle.active_kek_gen == 1 {
                &keks_v1
            } else {
                &keks_v2
            };

            match op {
                // 0..=2: AdvanceClock (short < STAGE_INTERVAL, exact STAGE_INTERVAL, or > watermark+skew)
                0..=2 => {
                    let bucket = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
                    let delta = match bucket {
                        0 => tc.draw(gs::integers::<i64>().min_value(1_000).max_value(90_000)),
                        1 => STAGE_INTERVAL_MS,
                        _ => STAGE_INTERVAL_MS + TICKET_SKEW_MS + 350_000,
                    };
                    oracle.now_ms = clock.advance(delta);
                }

                // 3..=4: StageKey (clean)
                3 | 4 => {
                    let staged = rt
                        .block_on(stage_ticket_signing_key(
                            &store,
                            ledger.as_ref(),
                            &NativeMlDsa65,
                            &NativeSeedKeyWrap,
                            active_keks,
                            &org,
                            &clock,
                            ids.as_ref(),
                        ))
                        .expect("clean stage succeeds");
                    oracle.spend_reservation(oracle.active_kek_gen);
                    oracle.log_seq += 1;
                    assert_eq!(staged.log_seq, oracle.log_seq);
                    oracle.keys.insert(
                        staged.kid.clone(),
                        OracleKey {
                            kid: staged.kid.clone(),
                            public_key: staged.derived_public_key.clone(),
                            lifecycle: TicketKeyLifecycle::Staged,
                            lifecycle_generation: 1,
                            staged_at_ms: oracle.now_ms,
                            last_issued_expires_at_ms: None,
                            kek_generation: oracle.active_kek_gen,
                        },
                    );
                    let log = rt
                        .block_on(list_revocation_log(&store))
                        .expect("list log after stage");
                    assert_eq!(
                        log.last().expect("log entry").event,
                        CentralRevocationEvent::TicketKeyStaged {
                            kid: staged.kid,
                            public_key_b64url: URL_SAFE_NO_PAD
                                .encode(staged.derived_public_key.as_ref()),
                        }
                    );
                    *reached.get_mut("staged_ok").expect("bin") += 1;
                }

                // 5: StageKey fault OR stale-KEK refusal (after floor raise)
                5 => {
                    let try_stale = oracle.org_floor >= 2 && tc.draw(gs::booleans());
                    if try_stale {
                        let err = rt
                            .block_on(stage_ticket_signing_key(
                                &store,
                                ledger.as_ref(),
                                &NativeMlDsa65,
                                &NativeSeedKeyWrap,
                                &keks_v1,
                                &org,
                                &clock,
                                ids.as_ref(),
                            ))
                            .unwrap_err();
                        assert!(matches!(
                            err,
                            TicketKeyCustodyError::Ledger {
                                error: KekLedgerError::StaleKekWriter {
                                    write_generation: 1,
                                    write_floor_generation: 2,
                                }
                            }
                        ));
                        *reached.get_mut("stale_kek_refused").expect("bin") += 1;
                    } else {
                        let err = rt
                            .block_on(stage_ticket_signing_key_with_fault(
                                &store,
                                ledger.as_ref(),
                                &NativeMlDsa65,
                                &NativeSeedKeyWrap,
                                active_keks,
                                &org,
                                &clock,
                                ids.as_ref(),
                                true,
                            ))
                            .unwrap_err();
                        assert_eq!(err, TicketKeyCustodyError::TransactionRolledBack);
                        oracle.spend_reservation(oracle.active_kek_gen);
                        rt.block_on(assert_snapshot_matches_oracle(
                            &store,
                            &cache,
                            active_keks,
                            &org,
                            &oracle,
                        ));
                        *reached.get_mut("stage_fault_rolled_back").expect("bin") += 1;
                    }
                }

                // 6: RotateKekAndRewrap (phase 1 -> phase 2)
                6 => {
                    if oracle.active_kek_gen == 1 {
                        let expected_old = oracle
                            .keys
                            .values()
                            .filter(|k| {
                                k.kek_generation == 1
                                    && matches!(
                                        k.lifecycle,
                                        TicketKeyLifecycle::Staged
                                            | TicketKeyLifecycle::Active
                                            | TicketKeyLifecycle::Grace
                                    )
                            })
                            .count() as u64;
                        assert_eq!(
                            rt.block_on(ledger.raise_write_floor(2))
                                .expect("raise ledger floor"),
                            2
                        );
                        oracle.ledger_floor = 2;
                        let floor = rt
                            .block_on(install_org_commit_floor(&store, 2, &clock, ids.as_ref()))
                            .expect("install org floor");
                        assert_eq!(floor.kek_commit_floor_generation, 2);
                        oracle.org_floor = 2;
                        oracle.active_kek_gen = 2;

                        let receipt = rt
                            .block_on(rewrap_org_signing_keys(
                                &store,
                                ledger.as_ref(),
                                &NativeMlDsa65,
                                &NativeSeedKeyWrap,
                                &keks_v2,
                                &org,
                                &old_kek_id,
                                &clock,
                            ))
                            .expect("rewrap succeeds");
                        assert_eq!(receipt.rewrapped_count, expected_old);
                        assert_eq!(receipt.old_rows_remaining, 0);
                        assert_eq!(receipt.floor_installed, 2);
                        assert!(!receipt.needs_resweep);
                        for _ in 0..expected_old {
                            oracle.spend_reservation(2);
                        }
                        for key in oracle.keys.values_mut() {
                            if key.kek_generation == 1
                                && matches!(
                                    key.lifecycle,
                                    TicketKeyLifecycle::Staged
                                        | TicketKeyLifecycle::Active
                                        | TicketKeyLifecycle::Grace
                                )
                            {
                                key.kek_generation = 2;
                            }
                        }
                        if expected_old > 0 {
                            let witness = rt
                                .block_on(inspect_org_rotation_witness(&store, &org, &old_kek_id))
                                .expect("witness");
                            assert_eq!(witness.old_rows, 0);
                            *reached.get_mut("rewrap_ok").expect("bin") += 1;
                        }
                    }
                }

                // 7..=9: ActivateKey (covers both StageIntervalNotElapsed refusal and valid activation + grace)
                7..=9 => {
                    let staged = oracle.staged_kids();
                    if !staged.is_empty() {
                        let idx = tc.draw(
                            gs::integers::<usize>()
                                .min_value(0)
                                .max_value(staged.len() - 1),
                        );
                        let kid = staged[idx].clone();
                        let earliest = oracle.keys[&kid].staged_at_ms + STAGE_INTERVAL_MS;
                        let res = rt.block_on(activate_ticket_signing_key(
                            &store,
                            &org,
                            &kid,
                            &clock,
                            ids.as_ref(),
                        ));
                        if oracle.now_ms < earliest {
                            assert_eq!(
                                res.unwrap_err(),
                                TicketKeyCustodyError::StageIntervalNotElapsed {
                                    kid,
                                    now_ms: oracle.now_ms,
                                    earliest_activate_at_ms: earliest,
                                }
                            );
                            *reached.get_mut("activate_too_early_refused").expect("bin") += 1;
                        } else {
                            let prev_active = oracle.active_kid();
                            let receipt = res.expect("activation succeeds");
                            assert_eq!(receipt.lifecycle, TicketKeyLifecycle::Active);
                            assert_eq!(receipt.graced_previous_kid, prev_active);
                            if let Some(prev_kid) = prev_active {
                                let prev = oracle.keys.get_mut(&prev_kid).expect("prev active");
                                prev.lifecycle = TicketKeyLifecycle::Grace;
                                prev.lifecycle_generation += 1;
                                oracle.log_seq += 1;
                            }
                            let target = oracle.keys.get_mut(&kid).expect("target staged");
                            target.lifecycle = TicketKeyLifecycle::Active;
                            target.lifecycle_generation += 1;
                            oracle.log_seq += 1;
                            assert_eq!(receipt.log_seq, oracle.log_seq);
                            *reached.get_mut("activate_ok").expect("bin") += 1;
                        }
                    }
                }

                // 10..=12: IssueTicket (verifies signature through workspace-capability-ticket + watermark monotonicity)
                10..=12 => {
                    let ttl = tc.draw(gs::integers::<i64>().min_value(90_000).max_value(300_000));
                    let claims = make_claims(oracle.now_ms, ttl);
                    let res = rt.block_on(issue_workspace_capability_ticket(
                        &store,
                        Some(&cache),
                        &NativeMlDsa65,
                        &NativeSeedKeyWrap,
                        active_keks,
                        &org,
                        &claims,
                        &clock,
                        ids.as_ref(),
                    ));
                    if let Some(active_kid) = oracle.active_kid() {
                        let issued = res.expect("issuance succeeds with active key");
                        assert_eq!(issued.kid, active_kid);
                        assert_eq!(issued.lifecycle_at_release, TicketKeyLifecycle::Active);
                        assert_eq!(
                            issued.derived_public_key,
                            oracle.keys[&active_kid].public_key
                        );

                        let oracle_key_set = oracle.build_oracle_key_set();
                        let members = BTreeSet::from([claims.person_id]);
                        let ctx = AuthorityContext::for_router(
                            ticket_org,
                            claims.machine_id,
                            &members,
                            &oracle_key_set,
                        );
                        let verified = rt
                            .block_on(verify_ticket_with(
                                issued.token.as_bytes(),
                                &ctx,
                                u64::try_from(oracle.now_ms).expect("u64 now"),
                                |pk, msg, sig| {
                                    let pk = *pk;
                                    let msg = msg.to_vec();
                                    let sig = *sig;
                                    async move {
                                        let validity = NativeMlDsa65
                                            .verify_ml_dsa_65(&pk, &msg, &sig)
                                            .await
                                            .expect("native ml-dsa verify");
                                        Ok::<_, ()>(match validity {
                                            SignatureValidity::Valid => {
                                                SignatureCheckOutcome::Valid
                                            }
                                            SignatureValidity::Invalid => {
                                                SignatureCheckOutcome::Invalid
                                            }
                                        })
                                    }
                                },
                            ))
                            .expect("independent ticket verification succeeds");
                        assert_eq!(verified.body().person_id(), claims.person_id);
                        assert_eq!(verified.body().expires_at_ms(), claims.expires_at_ms);

                        let exp_i64 = i64::try_from(claims.expires_at_ms).expect("i64 exp");
                        let key_entry = oracle.keys.get_mut(&active_kid).expect("active key");
                        key_entry.last_issued_expires_at_ms = Some(
                            key_entry
                                .last_issued_expires_at_ms
                                .map_or(exp_i64, |prev| prev.max(exp_i64)),
                        );
                        assert_eq!(
                            rt.block_on(read_watermark(&store, &active_kid)),
                            key_entry.last_issued_expires_at_ms
                        );
                        *reached.get_mut("issue_ok").expect("bin") += 1;
                    } else {
                        assert_eq!(res.unwrap_err(), TicketKeyCustodyError::NoActiveSigningKey);
                    }
                }

                // 13..=15: RetireKey (covers both RetireWindowNotElapsed refusal and valid retirement)
                13..=15 => {
                    let watermarked = oracle.watermarked_retirable_candidates();
                    let candidates = if !watermarked.is_empty() && tc.draw(gs::booleans()) {
                        watermarked
                    } else {
                        oracle.retirable_candidates()
                    };
                    if !candidates.is_empty() {
                        let idx = tc.draw(
                            gs::integers::<usize>()
                                .min_value(0)
                                .max_value(candidates.len() - 1),
                        );
                        let kid = candidates[idx].clone();
                        let wm = oracle.keys[&kid].last_issued_expires_at_ms;
                        let res = rt.block_on(retire_ticket_signing_key(
                            &store,
                            Some(&cache),
                            &org,
                            &kid,
                            &clock,
                            ids.as_ref(),
                        ));
                        match wm {
                            Some(last_exp) if oracle.now_ms <= last_exp + TICKET_SKEW_MS => {
                                assert_eq!(
                                    res.unwrap_err(),
                                    TicketKeyCustodyError::RetireWindowNotElapsed {
                                        kid,
                                        now_ms: oracle.now_ms,
                                        cutoff_ms: last_exp + TICKET_SKEW_MS,
                                    }
                                );
                                *reached.get_mut("retire_too_early_refused").expect("bin") += 1;
                            }
                            _ => {
                                let receipt = res.expect("retire succeeds");
                                assert_eq!(receipt.lifecycle, TicketKeyLifecycle::Retired);
                                let entry = oracle.keys.get_mut(&kid).expect("key");
                                entry.lifecycle = TicketKeyLifecycle::Retired;
                                entry.lifecycle_generation += 1;
                                oracle.log_seq += 1;
                                assert_eq!(receipt.log_seq, oracle.log_seq);
                                assert!(!cache.contains_kid(&kid));
                                rt.block_on(assert_key_secret_cleared(&store, &kid, "retired"));
                                *reached.get_mut("retire_ok").expect("bin") += 1;
                            }
                        }
                    }
                }

                // 16: RevokeKey (emergency revoke + cache eviction + NULL wrapped_seed/kek_id)
                16 => {
                    let candidates = oracle.revocable_candidates();
                    if !candidates.is_empty() {
                        let idx = tc.draw(
                            gs::integers::<usize>()
                                .min_value(0)
                                .max_value(candidates.len() - 1),
                        );
                        let kid = candidates[idx].clone();
                        let receipt = rt
                            .block_on(revoke_ticket_signing_key(
                                &store,
                                Some(&cache),
                                &org,
                                &kid,
                                &clock,
                                ids.as_ref(),
                            ))
                            .expect("revoke succeeds");
                        assert_eq!(receipt.lifecycle, TicketKeyLifecycle::Revoked);
                        let entry = oracle.keys.get_mut(&kid).expect("key");
                        entry.lifecycle = TicketKeyLifecycle::Revoked;
                        entry.lifecycle_generation += 1;
                        oracle.log_seq += 1;
                        assert_eq!(receipt.log_seq, oracle.log_seq);
                        assert!(!cache.contains_kid(&kid));
                        rt.block_on(assert_key_secret_cleared(&store, &kid, "revoked"));
                        *reached.get_mut("revoke_ok").expect("bin") += 1;
                    }
                }

                // 17: SnapshotRead OR ReopenOrgStore (verifies automatic open-sync + durable parity)
                _ => {
                    let do_reopen = tc.draw(gs::booleans());
                    if do_reopen {
                        rt.block_on(store.close());
                        cache = TicketKeyOwnerCache::new();
                        store = open_tokio_org_store(
                            root.path(),
                            &org,
                            ledger.clone(),
                            clock_arc.clone(),
                            ids.clone(),
                        );
                        let floor = rt
                            .block_on(read_org_floor_state(&store))
                            .expect("read floor after reopen")
                            .expect("auto-open hook must populate org_kek_commit_floor");
                        assert_eq!(floor.kek_commit_floor_generation, oracle.org_floor);
                        assert!(!floor.needs_resweep);
                        rt.block_on(assert_snapshot_matches_oracle(
                            &store,
                            &cache,
                            active_keks,
                            &org,
                            &oracle,
                        ));
                        *reached.get_mut("reopen_synced").expect("bin") += 1;
                    } else {
                        rt.block_on(assert_snapshot_matches_oracle(
                            &store,
                            &cache,
                            active_keks,
                            &org,
                            &oracle,
                        ));
                    }
                }
            }

            let post_keks = if oracle.active_kek_gen == 1 {
                &keks_v1
            } else {
                &keks_v2
            };
            rt.block_on(assert_ledger_and_log_invariants(
                &store,
                ledger.as_ref(),
                &oracle,
            ));
            rt.block_on(assert_snapshot_matches_oracle(
                &store, &cache, post_keks, &org, &oracle,
            ));
        }

        rt.block_on(store.close());
        rt.block_on(ledger.close());
    })
    .settings(
        hegel::Settings::new()
            .test_cases(60)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();

    eprintln!("Tier 3 stateful Hegel reachability (test_cases=60, steps=24..=32): {reached:?}");
    for (label, count) in &reached {
        assert!(
            *count > 0,
            "Tier 3 stateful Hegel campaign did not reach required bin `{label}` (reached={reached:?})"
        );
    }
}
