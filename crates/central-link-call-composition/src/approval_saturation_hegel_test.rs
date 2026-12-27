//! Change 2 Hegel property test (without a host, without a clock):
//! Real 96-slot `SocketMacCallState`, 300 endings from one session end, random answer order,
//! interleaved parent notices, and random mid-flight socket loss + reconnect.
//! Proves: every ending arrives once (confirmed ones never re-offered), never two recovery runs
//! at once (`peak_recovery_runs <= 1`), never more than one page held (`peak_held_endings <= 8`),
//! and bounded termination on a single-thread executor with zero wall-clock timers.

#[path = "approval_saturation_hegel_transport.rs"]
mod transport;

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use approval_request_protocol::{RegisterRunReply, RouterRunId};
use fleet_approvals::{CommittedApprovalEffects, complete_approval_commit};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use workspace_ids::ApprovalRequestId;

use self::transport::{EndSessionLoan, HegelLedgerTransport, SeedBurstLoan, SharedLedgerTransport};
use super::paged_recovery_tests::StoreTx;
use crate::{
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalLinkApplication, HolderApplied, HolderCommand, HolderReply},
    composition_test_store::{CompositionStore, CountingIds, FixedClock},
};

async fn run_one_hegel_case(
    answer_picks: &[u16],
    notice_at: &[u16],
    drop_at: Option<u16>,
    saw_saturation: &AtomicBool,
    saw_deferred: &AtomicBool,
) {
    const ENDINGS: usize = 300;
    const NOTICES: usize = 4;
    const MAX_STEPS: usize = 40_000;

    let store = Arc::new(CompositionStore::open().await);
    let machine = store.machine().await;
    let (parent_id, parent_secret) = store
        .register_session(&machine, "parent-hegel", 1, 1_000)
        .await;
    let (ending_session, _) = store
        .register_delegate_session(
            &machine,
            "child-end-hegel",
            &parent_id,
            parent_secret.clone(),
            2,
            1_100,
        )
        .await;
    let (notice_session, _) = store
        .register_delegate_session(
            &machine,
            "child-notice-hegel",
            &parent_id,
            parent_secret,
            3,
            1_200,
        )
        .await;
    let run: RouterRunId = "019ac19f-aa00-7000-8000-00000000b301".parse().unwrap();

    let app = ApprovalLinkApplication {
        transactions: Arc::new(StoreTx {
            store: Arc::clone(&store),
        }),
        clock: Arc::new(FixedClock(2_000)),
        ids: Arc::new(CountingIds::default()),
    };
    let registered = app
        .apply_holder(machine.clone(), run.clone(), HolderCommand::Register)
        .await
        .unwrap();
    assert!(matches!(
        registered,
        HolderApplied::Answer {
            reply: HolderReply::Register(RegisterRunReply::Registered {}),
            ..
        }
    ));

    let expected_ids: BTreeSet<ApprovalRequestId> = {
        let mut loan = store.loan().await;
        let (_, ids) = complete_approval_commit(SeedBurstLoan {
            loan: &mut loan,
            machine: machine.clone(),
            run: run.clone(),
            ending_session: ending_session.clone(),
            notice_session,
            ending_count: ENDINGS,
            notice_count: NOTICES,
        })
        .await
        .unwrap();
        loan.commit().await;
        ids.into_iter().collect()
    };

    store.end_session(&machine, &ending_session, 3_500).await;
    let burst_offers: CommittedApprovalEffects = {
        let mut loan = store.loan().await;
        let (proof, pending) = complete_approval_commit(EndSessionLoan {
            loan: &mut loan,
            machine: machine.clone(),
            ending_session,
        })
        .await
        .unwrap();
        loan.commit().await;
        pending.release(&proof).unwrap()
    };
    assert_eq!(burst_offers.endings.len(), ENDINGS);

    let transport = Arc::new(HegelLedgerTransport::new(machine.clone(), run.clone()));
    let delivery = ApprovalDelivery {
        application: app,
        transport: Arc::new(SharedLedgerTransport(Arc::clone(&transport))),
    };
    assert!(transport.delivery.set(delivery.clone()).is_ok());
    let first_socket = transport.current_rounds().unwrap();

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut tasks = vec![tokio::task::spawn_local(delivery.offer_all(burst_offers))];
            let mut sockets = vec![first_socket];
            let mut answered_endings = 0_usize;
            let mut answered_before_drop = BTreeSet::new();
            let mut answered_after_drop = BTreeSet::new();
            let mut dropped = false;
            let mut pick_cursor = 0_usize;
            let mut notice_cursor = 0_usize;
            let mut terminated = false;

            for _step in 0..MAX_STEPS {
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
                while notice_cursor < notice_at.len()
                    && usize::from(notice_at[notice_cursor]) <= answered_endings
                {
                    notice_cursor += 1;
                    tasks.push(tokio::task::spawn_local(
                        delivery
                            .clone()
                            .recover_notices_after_announcement(machine.clone()),
                    ));
                }
                if !dropped && drop_at.is_some_and(|at| answered_endings >= usize::from(at)) {
                    dropped = true;
                    let old_socket = transport.drop_socket();
                    for _ in 0..64 {
                        tokio::task::yield_now().await;
                    }
                    if let Some(old) = old_socket {
                        assert!(!old.has_recovery_due());
                        assert!(old.peak_recovery_runs() <= 1);
                        assert!(old.peak_held_endings() <= 8);
                    }
                    let fresh = transport.reconnect();
                    sockets.push(fresh);
                    tasks.push(tokio::task::spawn_local(delivery.clone().recover_round(
                        machine.clone(),
                        Some(run.clone()),
                        true,
                    )));
                }
                if transport.in_flight_len() > 0 {
                    let pick = usize::from(answer_picks[pick_cursor % answer_picks.len()]);
                    pick_cursor += 1;
                    if let Some(id) = transport.answer_random(pick) {
                        answered_endings += 1;
                        if dropped {
                            assert!(
                                answered_after_drop.insert(id.clone()),
                                "ending {id} answered more than once after reconnect"
                            );
                        } else {
                            assert!(
                                answered_before_drop.insert(id.clone()),
                                "ending {id} answered more than once before drop"
                            );
                        }
                    }
                    continue;
                }
                if tasks.iter().all(tokio::task::JoinHandle::is_finished) {
                    terminated = true;
                    break;
                }
            }
            assert!(
                terminated,
                "delivery and recovery did not finish within {MAX_STEPS} steps"
            );
            for handle in tasks {
                handle.await.unwrap();
            }
            for socket in &sockets {
                assert!(
                    socket.peak_recovery_runs() <= 1,
                    "two recovery runs ran at once: peak={}",
                    socket.peak_recovery_runs()
                );
                assert!(
                    socket.peak_held_endings() <= 8,
                    "more than one page of endings held: peak={}",
                    socket.peak_held_endings()
                );
            }
            if !dropped {
                assert_eq!(answered_before_drop, expected_ids);
            } else {
                let combined: BTreeSet<_> = answered_before_drop
                    .union(&answered_after_drop)
                    .cloned()
                    .collect();
                assert_eq!(combined, expected_ids);
            }
        })
        .await;

    if transport.saw_saturation.load(Ordering::SeqCst) {
        saw_saturation.store(true, Ordering::SeqCst);
    }
    if transport.saw_deferred_recovery.load(Ordering::SeqCst) {
        saw_deferred.store(true, Ordering::SeqCst);
    }
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='owed'")
            .await,
        0
    );
    assert_eq!(
        store
            .count(
                "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE delivery_state='received_by_holder'"
            )
            .await,
        i64::try_from(ENDINGS).unwrap()
    );
}

#[test]
fn hegel_300_endings_96_ledger_random_order_notices_and_socket_loss() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let saw_saturation = AtomicBool::new(false);
    let saw_deferred = AtomicBool::new(false);
    let saw_drop = AtomicBool::new(false);
    let saw_no_drop = AtomicBool::new(false);

    Hegel::new(|case: TestCase| {
        let picks = case.draw(gs::vecs(gs::integers::<u16>()).min_size(16).max_size(64));
        let mut notice_at = case.draw(
            gs::vecs(gs::integers::<u16>().min_value(0).max_value(260))
                .min_size(1)
                .max_size(4),
        );
        notice_at.sort_unstable();
        let should_drop = case.draw(gs::booleans());
        let drop_at = if should_drop {
            saw_drop.store(true, Ordering::SeqCst);
            Some(case.draw(gs::integers::<u16>().min_value(1).max_value(250)))
        } else {
            saw_no_drop.store(true, Ordering::SeqCst);
            None
        };
        runtime.block_on(run_one_hegel_case(
            &picks,
            &notice_at,
            drop_at,
            &saw_saturation,
            &saw_deferred,
        ));
    })
    .settings(Settings::new().test_cases(12).seed(Some(261)))
    .run();

    assert!(
        saw_saturation.load(Ordering::SeqCst),
        "campaign must hit 96-slot saturation"
    );
    assert!(
        saw_deferred.load(Ordering::SeqCst),
        "campaign must defer recovery while active"
    );
    assert!(
        saw_drop.load(Ordering::SeqCst),
        "campaign must exercise mid-flight socket loss"
    );
    assert!(
        saw_no_drop.load(Ordering::SeqCst),
        "campaign must exercise full live-link delivery"
    );
}
