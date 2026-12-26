//! Fixed-seed Hegel history property for concurrent per-session wake handovers (T-0188 A & B):
//! every started handover ends in a final word owed to Central, no non-deferred wake is
//! submitted twice, each waiting wake is offered at most once per mark, and per-session arrival
//! order is preserved within each mark.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use hegel::generators as gs;
use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxReceiptRow, InboxStore, MachineLocalStore, WakeHandoff,
};
use tokio::sync::mpsc;
use workspace_ids::MessageId;
use workspace_model::central_mail::MessageRefusal;

use super::super::super::*;
use super::super::test_inbox;
use super::{BASE_MS, GatePort, HeldOffer, insert_wake, machine, session, wake_msg};
use crate::custody_run_group::CustodyStop;

#[derive(Clone, Copy, Debug)]
enum GenOutcome {
    Accepted,
    Refused,
    Deferred,
    Uncertain,
    HangUntilStop,
}

async fn wait_until_settled(inbox: &SharedRecipientInbox, ids: &BTreeSet<MessageId>) {
    loop {
        let scan = inbox
            .lock()
            .await
            .store
            .scan_wake_handoffs()
            .await
            .unwrap();
        assert!(scan.corrupt_rows.is_empty());
        let still_writing = scan
            .healthy
            .iter()
            .any(|row| ids.contains(&row.message_id) && matches!(row.handoff, WakeHandoff::Writing { .. }));
        if !still_writing {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[test]
fn generated_wake_handover_histories_deliver_every_started_word_without_resubmission() {
    const SEED: u64 = 0x0188_2026;
    let total_accepted = Arc::new(AtomicUsize::new(0));
    let total_refused = Arc::new(AtomicUsize::new(0));
    let total_deferred = Arc::new(AtomicUsize::new(0));
    let total_uncertain = Arc::new(AtomicUsize::new(0));
    let total_stopped_in_flight = Arc::new(AtomicUsize::new(0));
    let total_concurrent_marks = Arc::new(AtomicUsize::new(0));
    let total_within_mark_chains = Arc::new(AtomicUsize::new(0));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let c_acc = total_accepted.clone();
    let c_ref = total_refused.clone();
    let c_def = total_deferred.clone();
    let c_unc = total_uncertain.clone();
    let c_stop = total_stopped_in_flight.clone();
    let c_conc = total_concurrent_marks.clone();
    let c_chain = total_within_mark_chains.clone();

    hegel::Hegel::new(move |case| {
        let count = case.draw(gs::integers::<usize>().min_value(2).max_value(6));
        let mut plan = Vec::with_capacity(count);
        for index in 0..count {
            let sess = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
            let first = match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
                0 => GenOutcome::Accepted,
                1 => GenOutcome::Refused,
                2 => GenOutcome::Deferred,
                3 => GenOutcome::Uncertain,
                _ => GenOutcome::HangUntilStop,
            };
            let second = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                0 => GenOutcome::Accepted,
                1 => GenOutcome::Refused,
                _ => GenOutcome::Uncertain,
            };
            plan.push((u16::try_from(index + 1).unwrap(), sess, first, second));
        }

        rt.block_on(async {
            let root = tempfile::tempdir().unwrap();
            let db_path = root.path().join("machine.sqlite");
            let clock =
                Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
            let store = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());
            let inbox = test_inbox(store, machine(), clock.clone());

            let mut msg_session: BTreeMap<MessageId, u8> = BTreeMap::new();
            let mut msg_rank: BTreeMap<MessageId, usize> = BTreeMap::new();
            let mut msg_plan: BTreeMap<MessageId, (GenOutcome, GenOutcome)> = BTreeMap::new();
            let mut waiting_ids: BTreeSet<MessageId> = BTreeSet::new();
            for (rank, (n, sess, first, second)) in plan.iter().enumerate() {
                let target = session(&format!("s{sess}"));
                let record = wake_msg(*n, &target, clock.utc_now());
                insert_wake(&inbox, &record, BASE_MS + i64::from(*n)).await;
                msg_session.insert(record.message_id.clone(), *sess);
                msg_rank.insert(record.message_id.clone(), rank);
                msg_plan.insert(record.message_id.clone(), (*first, *second));
                waiting_ids.insert(record.message_id);
            }

            let (tx, mut rx) = mpsc::unbounded_channel();
            let stop = CustodyStop::new();
            let runner = WakeHandoverRunner::new(
                Some(Arc::new(GatePort(tx))),
                inbox.clone(),
                clock.clone(),
                stop.0.subscribe(),
            );
            let task = tokio::spawn(async move {
                runner.run(|error| panic!("runner error: {error}")).await;
            });

            let mut finalized: BTreeSet<MessageId> = BTreeSet::new();
            let mut deferred_once: BTreeSet<MessageId> = BTreeSet::new();
            let mut hanging_sessions: BTreeSet<u8> = BTreeSet::new();
            let mut held_until_stop: Vec<HeldOffer> = Vec::new();

            let mut mark = next_mark_after(clock.now());
            for _ in 0..3 {
                // Compute exactly which wakes should be offered during this mark: every
                // waiting wake on a session that is not hanging, stopping for a session if
                // one of its wakes hangs during this mark.
                let mut per_session_waiting: BTreeMap<u8, Vec<MessageId>> = BTreeMap::new();
                for id in &waiting_ids {
                    let sess = msg_session[id];
                    if !hanging_sessions.contains(&sess) {
                        per_session_waiting.entry(sess).or_default().push(id.clone());
                    }
                }
                let mut expected_this_mark = 0usize;
                for ids in per_session_waiting.values_mut() {
                    ids.sort_by_key(|id| msg_rank[id]);
                    for id in ids.iter() {
                        expected_this_mark += 1;
                        let (first, second) = msg_plan[id];
                        let chosen = if deferred_once.contains(id) {
                            second
                        } else {
                            first
                        };
                        if matches!(chosen, GenOutcome::HangUntilStop) {
                            break;
                        }
                    }
                }
                if per_session_waiting.len() >= 2
                    || (!per_session_waiting.is_empty() && !hanging_sessions.is_empty())
                {
                    c_conc.fetch_add(1, Ordering::Relaxed);
                }

                clock.advance_to(mark).unwrap();
                let mut offered_this_mark: BTreeSet<MessageId> = BTreeSet::new();
                let mut settled_this_mark: BTreeSet<MessageId> = BTreeSet::new();
                let mut per_session_in_mark: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
                while offered_this_mark.len() < expected_this_mark {
                    let first_offer = rx.recv().await.unwrap();
                    let mut wave = vec![first_offer];
                    while let Ok(more) = rx.try_recv() {
                        wave.push(more);
                    }
                    let mut wave_sessions = BTreeSet::new();
                    for offer in wave {
                        let id = offer.request.message_id.clone();
                        let sess = msg_session[&id];
                        assert!(
                            !hanging_sessions.contains(&sess),
                            "session {sess} already has a handover in flight"
                        );
                        assert!(
                            wave_sessions.insert(sess),
                            "at most one wake per session in flight at once"
                        );
                        assert!(
                            offered_this_mark.insert(id.clone()),
                            "waiting wake {id} offered more than once within one mark"
                        );
                        assert!(
                            !finalized.contains(&id),
                            "a non-deferred wake must never be submitted twice: {id}"
                        );
                        let ranks = per_session_in_mark.entry(sess).or_default();
                        let rank = msg_rank[&id];
                        if let Some(&prev) = ranks.last() {
                            assert!(
                                rank > prev,
                                "session {sess} broke arrival order within a mark: {prev} then {rank}"
                            );
                            c_chain.fetch_add(1, Ordering::Relaxed);
                        }
                        ranks.push(rank);

                        let (first, second) = msg_plan[&id];
                        let chosen = if deferred_once.contains(&id) {
                            second
                        } else {
                            first
                        };
                        match chosen {
                            GenOutcome::Accepted => {
                                c_acc.fetch_add(1, Ordering::Relaxed);
                                finalized.insert(id.clone());
                                waiting_ids.remove(&id);
                                settled_this_mark.insert(id);
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Accepted {
                                        accepted_at: clock.utc_now(),
                                    }))
                                    .unwrap();
                            }
                            GenOutcome::Refused => {
                                c_ref.fetch_add(1, Ordering::Relaxed);
                                finalized.insert(id.clone());
                                waiting_ids.remove(&id);
                                settled_this_mark.insert(id);
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Refused(
                                        MessageRefusal::CannotSteer,
                                    )))
                                    .unwrap();
                            }
                            GenOutcome::Deferred => {
                                c_def.fetch_add(1, Ordering::Relaxed);
                                deferred_once.insert(id.clone());
                                settled_this_mark.insert(id);
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Deferred))
                                    .unwrap();
                            }
                            GenOutcome::Uncertain => {
                                c_unc.fetch_add(1, Ordering::Relaxed);
                                finalized.insert(id.clone());
                                waiting_ids.remove(&id);
                                settled_this_mark.insert(id);
                                offer.complete.send(Err(WakeHandoverUncertain)).unwrap();
                            }
                            GenOutcome::HangUntilStop => {
                                c_stop.fetch_add(1, Ordering::Relaxed);
                                finalized.insert(id.clone());
                                waiting_ids.remove(&id);
                                hanging_sessions.insert(sess);
                                held_until_stop.push(offer);
                            }
                        }
                    }
                }
                wait_until_settled(&inbox, &settled_this_mark).await;
                assert!(
                    rx.try_recv().is_err(),
                    "no deferred wake may be offered a second time in the same mark"
                );
                mark = next_mark_after(mark);
            }

            stop.request();
            task.await.unwrap();
            drop(held_until_stop);
            drop(inbox);

            let reopened = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());
            let reopened_inbox = test_inbox(reopened, machine(), clock.clone());
            let stop2 = CustodyStop::new();
            let (tx2, mut rx2) = mpsc::unbounded_channel();
            let runner2 = WakeHandoverRunner::new(
                Some(Arc::new(GatePort(tx2))),
                reopened_inbox.clone(),
                clock.clone(),
                stop2.0.subscribe(),
            );
            let task2 = tokio::spawn(async move {
                runner2
                    .run(|error| panic!("restarted runner error: {error}"))
                    .await;
            });
            wait_until_settled(&reopened_inbox, &finalized).await;
            stop2.request();
            task2.await.unwrap();
            assert!(
                rx2.try_recv().is_err(),
                "no handover runs before the next mark"
            );

            let rows_scan = reopened_inbox
                .lock()
                .await
                .store
                .scan_wake_handoffs()
                .await
                .unwrap();
            assert!(rows_scan.corrupt_rows.is_empty());
            let rows = rows_scan.healthy;
            let owed_scan = reopened_inbox
                .lock()
                .await
                .store
                .owed_handoff_receipts()
                .await
                .unwrap();
            assert!(owed_scan.corrupt_rows.is_empty());
            let owed_ids: BTreeSet<MessageId> = owed_scan
                .healthy
                .into_iter()
                .filter_map(|row| match row {
                    InboxReceiptRow::Wake(w) => Some(w.message_id),
                    InboxReceiptRow::Direct(_) | InboxReceiptRow::Decision { .. } => None,
                })
                .collect();
            for id in &finalized {
                let row = rows.iter().find(|r| &r.message_id == id).unwrap();
                assert!(
                    matches!(
                        row.handoff,
                        WakeHandoff::Seen {
                            receipt: HandoffReceiptState::Owed,
                            ..
                        } | WakeHandoff::Refused {
                            receipt: HandoffReceiptState::Owed,
                            ..
                        } | WakeHandoff::NotKnown {
                            receipt: HandoffReceiptState::Owed,
                        }
                    ),
                    "finalized wake {id} must owe a final word, got {:?}",
                    row.handoff
                );
                assert!(
                    owed_ids.contains(id),
                    "finalized wake {id} missing from owed_handoff_receipts"
                );
            }
        });
    })
    .settings(hegel::Settings::new().test_cases(32).seed(Some(SEED)))
    .run();

    let acc = total_accepted.load(Ordering::Relaxed);
    let rfs = total_refused.load(Ordering::Relaxed);
    let def = total_deferred.load(Ordering::Relaxed);
    let unc = total_uncertain.load(Ordering::Relaxed);
    let stp = total_stopped_in_flight.load(Ordering::Relaxed);
    let conc = total_concurrent_marks.load(Ordering::Relaxed);
    let chains = total_within_mark_chains.load(Ordering::Relaxed);
    eprintln!(
        "hegel wake_handover seed={SEED:#x} counts: accepted={acc} refused={rfs} deferred={def} uncertain={unc} stopped_in_flight={stp} concurrent_marks={conc} within_mark_chains={chains}"
    );
    assert!(acc > 0 && rfs > 0 && def > 0 && unc > 0 && stp > 0 && conc > 0 && chains > 0);
}
