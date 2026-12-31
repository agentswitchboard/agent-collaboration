//! Fixed-seed Hegel history property for per-session wake handover tasks (T-0188, T-0220):
//! injects claim and save faults (before and after write), arriving offers, marks between save
//! and line exit, and a port sharing a tokio mutex with the recipient directory; proves every
//! started handover ends in a word owed to Central, no non-deferred wake is submitted twice, no
//! wake is offered more often than marks have passed since it arrived, arrival order holds within
//! each line, arriving offers never need the 10 s clock, and unoffered wakes never end NotKnown.
//! The arriving wake has a session of its own: one that arrives for a running session after a
//! passed mark may be offered when that line ends, before a mark of its own.

use router_clock::ClockNow as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    future::pending,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::DeliveryMessage;
use hegel::generators as gs;
use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxDecision, InboxReceiptRow, InboxStore, MachineLocalStore, WakeHandoff,
};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use workspace_ids::MessageId;
use workspace_model::central_mail::MessageRefusal;

use super::super::super::*;
use super::super::{sqlite_write_failure, test_inbox};
use super::{BASE_MS, HeldOffer, insert_wake, machine, session, wake_msg};
use crate::{
    custody_run_group::CustodyStop,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
};

#[path = "wake_handover_property_support_test.rs"]
mod support;
use support::{
    PropertyCounts, SharedLockDirectory, SharedLockGatePort, TimedHeldOffer, wait_no_writing,
};

#[derive(Clone, Copy, Debug)]
enum GenOutcome {
    Accepted,
    Refused,
    Deferred,
    Uncertain,
    HangUntilStop,
}

#[test]
fn generated_wake_handover_histories_deliver_every_started_word_without_resubmission() {
    const SEED: u64 = 0x0188_2026;
    let counts = Arc::new(PropertyCounts::default());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let counts_ref = counts.clone();

    hegel::Hegel::new(move |case| {
        let count = case.draw(gs::integers::<usize>().min_value(3).max_value(6));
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
            let second = match case.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
                0 => GenOutcome::Accepted,
                1 => GenOutcome::Refused,
                2 => GenOutcome::Deferred,
                _ => GenOutcome::Uncertain,
            };
            let third = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                0 => GenOutcome::Accepted,
                1 => GenOutcome::Refused,
                _ => GenOutcome::Uncertain,
            };
            plan.push((
                u16::try_from(index + 1).unwrap(),
                sess,
                [first, second, third],
            ));
        }
        let claim_fault_kind = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let save_fault_kind = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let arrive_mid_run = case.draw(gs::booleans());
        let mark_after_save = case.draw(gs::booleans());

        rt.block_on(async {
            let root = tempfile::tempdir().unwrap();
            let db_path = root.path().join("machine.sqlite");
            let clock =
                Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(BASE_MS)).unwrap());
            let store = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());
            let store_lock = Arc::new(AsyncMutex::new(()));
            let inbox: SharedRecipientInbox = Arc::new(AsyncMutex::new(RecipientInbox::new(
                store,
                machine(),
                Arc::new(SharedLockDirectory {
                    store_lock: store_lock.clone(),
                }),
                clock.clone(),
            )));

            let mut msg_session: BTreeMap<MessageId, u8> = BTreeMap::new();
            let mut msg_rank: BTreeMap<MessageId, usize> = BTreeMap::new();
            let mut msg_plan: BTreeMap<MessageId, [GenOutcome; 3]> = BTreeMap::new();
            let mut marks_before_arrival: BTreeMap<MessageId, usize> = BTreeMap::new();
            for (rank, (n, sess, outcomes)) in plan.iter().enumerate() {
                let target = session(&format!("s{sess}"));
                let record = wake_msg(*n, &target, clock.utc_now());
                insert_wake(&inbox, &record, BASE_MS + i64::from(*n)).await;
                msg_session.insert(record.message_id.clone(), *sess);
                msg_rank.insert(record.message_id.clone(), rank);
                msg_plan.insert(record.message_id.clone(), *outcomes);
                marks_before_arrival.insert(record.message_id.clone(), 0);
            }

            let (tx, mut rx) = mpsc::unbounded_channel();
            let stop = CustodyStop::new();
            let mut runner = WakeHandoverRunner::new(
                None,
                inbox.clone(),
                clock.clone(),
                stop.0.subscribe(),
            );
            let faults_handle = runner.faults.clone();
            runner.port = Some(Arc::new(SharedLockGatePort {
                clock: clock.clone(),
                faults: faults_handle.clone(),
                store_lock,
                tx,
            }));
            let claim_fault = match claim_fault_kind {
                1 => Some(ClaimFault::BeforeWrite(
                    sqlite_write_failure(root.path()).await,
                )),
                2 => Some(ClaimFault::AfterWrite(
                    sqlite_write_failure(root.path()).await,
                )),
                _ => None,
            };
            let save_fault = match save_fault_kind {
                1 => Some(SaveFault::BeforeWrite(
                    sqlite_write_failure(root.path()).await,
                )),
                2 => Some(SaveFault::AfterWrite(
                    sqlite_write_failure(root.path()).await,
                )),
                _ => None,
            };
            {
                let mut faults = faults_handle.lock().unwrap();
                if let Some(fault) = claim_fault {
                    faults.claim_faults.push_back(fault);
                }
                if let Some(fault) = save_fault {
                    faults.save_faults.push_back(fault);
                }
            }
            let reported_errors = Arc::new(AtomicUsize::new(0));
            let err_counter = reported_errors.clone();
            let task = tokio::spawn(async move {
                runner
                    .run(|_| {
                        err_counter.fetch_add(1, Ordering::Relaxed);
                    })
                    .await;
            });

            let mut finalized: BTreeSet<MessageId> = BTreeSet::new();
            let mut ever_offered: BTreeSet<MessageId> = BTreeSet::new();
            let mut offer_count: BTreeMap<MessageId, usize> = BTreeMap::new();
            let mut defer_count: BTreeMap<MessageId, usize> = BTreeMap::new();
            let mut hanging_ids: BTreeSet<MessageId> = BTreeSet::new();
            let mut hanging_sessions: BTreeSet<u8> = BTreeSet::new();
            let mut held_until_stop: Vec<HeldOffer> = Vec::new();
            let mut arrival_sent = false;
            let mut injected_after_save = false;
            let mut ranks_by_line: BTreeMap<(u8, usize), Vec<usize>> = BTreeMap::new();
            let mut sessions_by_mark: BTreeMap<SyncTime, BTreeSet<u8>> = BTreeMap::new();
            let mut last_offered_at: BTreeMap<MessageId, SyncTime> = BTreeMap::new();
            let mut inserted_after_mark: BTreeMap<MessageId, SyncTime> = BTreeMap::new();

            let mut mark = next_mark_after(clock.now());
            let mut marks_advanced: usize = 0;
            for mark_idx in 0..4 {
                clock.advance_to(mark).unwrap();
                marks_advanced += 1;

                // Inject an arriving offer mid-run on mark 0 once mark 0 has scanned and its
                // lines are running and contending on the shared session-store lock.
                // It must complete without moving the clock.
                let arriving_handle = if arrive_mid_run && !arrival_sent && mark_idx == 0 {
                    while faults_handle.lock().unwrap().marks_started < marks_advanced {
                        tokio::task::yield_now().await;
                    }
                    arrival_sent = true;
                    let arrive_target = session("s3");
                    let arrive_record = wake_msg(90, &arrive_target, clock.utc_now());
                    msg_session.insert(arrive_record.message_id.clone(), 3);
                    msg_rank.insert(arrive_record.message_id.clone(), 100);
                    msg_plan.insert(
                        arrive_record.message_id.clone(),
                        [
                            GenOutcome::Accepted,
                            GenOutcome::Accepted,
                            GenOutcome::Accepted,
                        ],
                    );
                    marks_before_arrival.insert(arrive_record.message_id.clone(), marks_advanced);
                    inserted_after_mark.insert(arrive_record.message_id.clone(), mark);
                    let offer = ValidatedDeliveryOffer::new(
                        Box::new(DeliveryMessage::System(arrive_record)),
                        None,
                    )
                    .unwrap();
                    let first_offer = inbox
                        .lock()
                        .await
                        .start_offer(offer, clock.utc_now())
                        .unwrap();
                    let offer_inbox = inbox.clone();
                    Some(tokio::spawn(async move {
                        RecipientInbox::keep_shared_offer(&offer_inbox, first_offer, pending())
                            .await
                    }))
                } else {
                    None
                };

                // Drain every offer produced during this mark until start_mark_lines has
                // finished and every non-hanging session line has exited cleanly.
                loop {
                    let next_offer = if let Ok(offer) = rx.try_recv() {
                        Some(offer)
                    } else {
                        let done = {
                            let f = faults_handle.lock().unwrap();
                            f.marks_started >= marks_advanced
                                && f.running_lines <= hanging_sessions.len()
                        };
                        if done {
                            rx.try_recv().ok()
                        } else {
                            tokio::task::yield_now().await;
                            continue;
                        }
                    };
                    let Some(TimedHeldOffer {
                        offer,
                        offered_at,
                        line_gen,
                    }) = next_offer
                    else {
                        break;
                    };
                    let id = offer.request.message_id.clone();
                    let sess = msg_session[&id];
                    ever_offered.insert(id.clone());
                    last_offered_at.insert(id.clone(), offered_at);
                    assert!(
                        !hanging_sessions.contains(&sess),
                        "session {sess} already has a handover in flight"
                    );
                    let offers = offer_count.entry(id.clone()).or_insert(0);
                    *offers += 1;
                    let marks_since_arrival = marks_advanced - marks_before_arrival[&id];
                    assert!(
                        *offers <= marks_since_arrival,
                        "wake {id} offered {offers} times with only {marks_since_arrival} marks since arrival"
                    );
                    assert!(
                        !finalized.contains(&id),
                        "a non-deferred wake must never be submitted twice: {id}"
                    );
                    sessions_by_mark.entry(offered_at).or_default().insert(sess);
                    let ranks = ranks_by_line.entry((sess, line_gen)).or_default();
                    let rank = msg_rank[&id];
                    if let Some(&prev) = ranks.last() {
                        assert!(
                            rank > prev,
                            "session {sess} line {line_gen} broke arrival order: {prev} then {rank}"
                        );
                        counts_ref
                            .within_mark_chains
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    ranks.push(rank);

                    let prior_deferrals = defer_count.get(&id).copied().unwrap_or(0);
                    let chosen = msg_plan[&id][prior_deferrals.min(2)];
                    match chosen {
                        GenOutcome::Accepted => {
                            counts_ref.accepted.fetch_add(1, Ordering::Relaxed);
                            finalized.insert(id);
                            offer
                                .complete
                                .send(Ok(WakeHandoverOutcome::Accepted {
                                    accepted_at: clock.utc_now(),
                                }))
                                .unwrap();
                        }
                        GenOutcome::Refused => {
                            counts_ref.refused.fetch_add(1, Ordering::Relaxed);
                            finalized.insert(id);
                            offer
                                .complete
                                .send(Ok(WakeHandoverOutcome::Refused(
                                    MessageRefusal::CannotSteer,
                                )))
                                .unwrap();
                        }
                        GenOutcome::Deferred => {
                            counts_ref.deferred.fetch_add(1, Ordering::Relaxed);
                            let defers = defer_count.entry(id).or_insert(0);
                            *defers += 1;
                            if *defers >= 2 {
                                counts_ref.deferred_twice.fetch_add(1, Ordering::Relaxed);
                            }
                            if mark_after_save
                                && !injected_after_save
                                && arriving_handle.is_none()
                            {
                                injected_after_save = true;
                                let (arrived_tx, arrived_rx) = oneshot::channel();
                                let (release_tx, release_rx) = oneshot::channel();
                                faults_handle.lock().unwrap().after_save =
                                    Some((arrived_tx, release_rx));
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Deferred))
                                    .unwrap();
                                arrived_rx.await.unwrap();
                                mark = next_mark_after(mark);
                                clock.advance_to(mark).unwrap();
                                marks_advanced += 1;
                                loop {
                                    if faults_handle.lock().unwrap().marks_started >= marks_advanced
                                    {
                                        break;
                                    }
                                    tokio::task::yield_now().await;
                                }
                                counts_ref
                                    .marks_between_save_and_exit
                                    .fetch_add(1, Ordering::Relaxed);
                                release_tx.send(()).unwrap();
                            } else {
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Deferred))
                                    .unwrap();
                            }
                        }
                        GenOutcome::Uncertain => {
                            counts_ref.uncertain.fetch_add(1, Ordering::Relaxed);
                            finalized.insert(id);
                            offer.complete.send(Err(WakeHandoverUncertain)).unwrap();
                        }
                        GenOutcome::HangUntilStop => {
                            counts_ref
                                .stopped_in_flight
                                .fetch_add(1, Ordering::Relaxed);
                            finalized.insert(id.clone());
                            hanging_ids.insert(id);
                            hanging_sessions.insert(sess);
                            held_until_stop.push(offer);
                        }
                    }
                }
                let sessions_in_mark = sessions_by_mark.get(&mark).map_or(0, BTreeSet::len);
                if sessions_in_mark >= 2
                    || (sessions_in_mark > 0 && !hanging_sessions.is_empty())
                {
                    counts_ref
                        .concurrent_marks
                        .fetch_add(1, Ordering::Relaxed);
                }
                if let Some(handle) = arriving_handle {
                    let result = handle.await.unwrap().unwrap();
                    assert_eq!(
                        result,
                        InboxOfferResult::Recorded {
                            decision: InboxDecision::Accepted,
                        }
                    );
                    assert_eq!(clock.now(), mark, "arriving offer must not need clock move");
                    counts_ref.arriving_offers.fetch_add(1, Ordering::Relaxed);
                }

                // T-0220 assertion: after each mark settles, every wake that is Waiting and
                // whose session has no running line (and no pending open save from a fault)
                // must have been offered since this mark.
                let open_save_sessions = faults_handle.lock().unwrap().open_save_sessions.clone();
                let post_mark_scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
                assert!(post_mark_scan.corrupt_rows.is_empty());
                for row in &post_mark_scan.healthy {
                    if row.handoff == WakeHandoff::Waiting {
                        let sess = msg_session[&row.message_id];
                        let arrived_after_this_mark =
                            inserted_after_mark.get(&row.message_id) == Some(&mark);
                        if !hanging_sessions.contains(&sess)
                            && !open_save_sessions.contains(&row.target)
                            && !arrived_after_this_mark
                        {
                            assert_eq!(
                                last_offered_at.get(&row.message_id).copied(),
                                Some(mark),
                                "waiting wake {} (session s{sess}) was not offered since mark {:?}",
                                row.message_id,
                                mark
                            );
                        }
                    }
                }
                mark = next_mark_after(mark);
            }

            stop.request();
            task.await.unwrap();
            {
                let f = faults_handle.lock().unwrap();
                counts_ref.claim_fail_before.fetch_add(f.claim_fail_before_hits, Ordering::Relaxed);
                counts_ref.claim_fail_after.fetch_add(f.claim_fail_after_hits, Ordering::Relaxed);
                counts_ref.save_fail_before.fetch_add(f.save_fail_before_hits, Ordering::Relaxed);
                counts_ref.save_fail_after.fetch_add(f.save_fail_after_hits, Ordering::Relaxed);
            }
            drop(held_until_stop);
            drop(inbox);

            let reopened = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());
            let reopened_inbox = test_inbox(reopened, machine(), clock.clone());
            let stop2 = CustodyStop::new();
            let (tx2, mut rx2) = mpsc::unbounded_channel();
            let mut runner2 = WakeHandoverRunner::new(None, reopened_inbox.clone(), clock.clone(), stop2.0.subscribe());
            runner2.port = Some(Arc::new(SharedLockGatePort {
                clock: clock.clone(),
                faults: runner2.faults.clone(),
                store_lock: Arc::new(AsyncMutex::new(())),
                tx: tx2,
            }));
            let task2 = tokio::spawn(async move {
                runner2.run(|error| panic!("restarted runner error: {error}")).await;
            });
            wait_no_writing(&reopened_inbox, &BTreeSet::new()).await;
            stop2.request();
            task2.await.unwrap();
            assert!(rx2.try_recv().is_err(), "no handover runs before the next mark");

            let rows_scan = reopened_inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
            assert!(rows_scan.corrupt_rows.is_empty());
            let rows = rows_scan.healthy;
            let owed_scan = reopened_inbox.lock().await.store.owed_handoff_receipts().await.unwrap();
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
                        WakeHandoff::Seen { receipt: HandoffReceiptState::Owed, .. }
                            | WakeHandoff::Refused { receipt: HandoffReceiptState::Owed, .. }
                            | WakeHandoff::NotKnown { receipt: HandoffReceiptState::Owed }
                    ),
                    "finalized wake {id} must owe a final word, got {:?}",
                    row.handoff
                );
                assert!(owed_ids.contains(id), "finalized wake {id} missing from owed_handoff_receipts");
            }
            // T-0215 invariant: a wake that was never offered to the port is never NotKnown.
            for row in &rows {
                if !ever_offered.contains(&row.message_id) {
                    assert!(
                        !matches!(row.handoff, WakeHandoff::NotKnown { .. }),
                        "T-0215: wake {} was never offered yet ended in {:?}",
                        row.message_id,
                        row.handoff
                    );
                }
            }
        });
    })
    .settings(hegel::Settings::new().test_cases(32).seed(Some(SEED)))
    .run();

    counts.assert_all_reached(SEED);
}
