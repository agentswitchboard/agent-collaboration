//! Fixed-seed Hegel history property for per-session wake handover tasks (T-0188 A & B, CHANGE-2):
//! injects claim and save faults (before and after write), arriving offers, and a port sharing
//! a tokio mutex with the recipient directory; proves every started handover ends in a word owed
//! to Central, no non-deferred wake is submitted twice, each waiting wake is offered at most once
//! per mark, arrival order holds within each mark, and arriving offers never need the 10 s clock.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::{Future, pending, ready},
    pin::Pin,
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
use workspace_ids::{MessageId, SessionId};
use workspace_model::central_mail::MessageRefusal;

use super::super::super::*;
use super::super::{sqlite_write_failure, test_inbox};
use super::{BASE_MS, HeldOffer, insert_wake, machine, session, wake_msg};
use crate::{
    custody_run_group::CustodyStop,
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{
        DeliveryKind, RecipientSessionAnswer, RecipientSessionDirectory, SavedDelivery,
        SavedDeliveryRead,
    },
};

#[derive(Clone, Copy, Debug)]
enum GenOutcome {
    Accepted,
    Refused,
    Deferred,
    Uncertain,
    HangUntilStop,
}

struct SharedLockDirectory {
    store_lock: Arc<AsyncMutex<()>>,
}

impl RecipientSessionDirectory for SharedLockDirectory {
    fn saved_delivery<'a>(
        &'a self,
        _id: &'a SessionId,
        _kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(async move {
            let _guard = self.store_lock.lock().await;
            tokio::task::yield_now().await;
            SavedDelivery::Unrestricted
        })
    }

    fn query_recipient_session<'lookup>(
        &'lookup self,
        _session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(ready(RecipientSessionAnswer::KnownOnce))
    }
}

struct SharedLockGatePort {
    store_lock: Arc<AsyncMutex<()>>,
    tx: mpsc::UnboundedSender<HeldOffer>,
}

impl WakeDeliveryPort for SharedLockGatePort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let guard = self.store_lock.lock().await;
            tokio::task::yield_now().await;
            drop(guard);
            let (complete, outcome) = oneshot::channel();
            let _ = self.tx.send(HeldOffer { request, complete });
            match outcome.await {
                Ok(answer) => answer,
                Err(_) => Err(WakeHandoverUncertain),
            }
        })
    }
}

async fn wait_no_writing(inbox: &SharedRecipientInbox, exclude: &BTreeSet<MessageId>) {
    loop {
        let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
        assert!(scan.corrupt_rows.is_empty());
        let writing = scan.healthy.iter().any(|row| {
            !exclude.contains(&row.message_id) && matches!(row.handoff, WakeHandoff::Writing { .. })
        });
        if !writing {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[derive(Default)]
struct PropertyCounts {
    accepted: AtomicUsize,
    refused: AtomicUsize,
    deferred: AtomicUsize,
    uncertain: AtomicUsize,
    stopped_in_flight: AtomicUsize,
    concurrent_marks: AtomicUsize,
    within_mark_chains: AtomicUsize,
    claim_fail_before: AtomicUsize,
    claim_fail_after: AtomicUsize,
    save_fail_before: AtomicUsize,
    save_fail_after: AtomicUsize,
    arriving_offers: AtomicUsize,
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
            let second = match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                0 => GenOutcome::Accepted,
                1 => GenOutcome::Refused,
                _ => GenOutcome::Uncertain,
            };
            plan.push((u16::try_from(index + 1).unwrap(), sess, first, second));
        }
        let claim_fault_kind = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let save_fault_kind = case.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let arrive_mid_run = case.draw(gs::booleans());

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
            let mut msg_plan: BTreeMap<MessageId, (GenOutcome, GenOutcome)> = BTreeMap::new();
            for (rank, (n, sess, first, second)) in plan.iter().enumerate() {
                let target = session(&format!("s{sess}"));
                let record = wake_msg(*n, &target, clock.utc_now());
                insert_wake(&inbox, &record, BASE_MS + i64::from(*n)).await;
                msg_session.insert(record.message_id.clone(), *sess);
                msg_rank.insert(record.message_id.clone(), rank);
                msg_plan.insert(record.message_id.clone(), (*first, *second));
            }

            let (tx, mut rx) = mpsc::unbounded_channel();
            let stop = CustodyStop::new();
            let runner = WakeHandoverRunner::new(
                Some(Arc::new(SharedLockGatePort { store_lock, tx })),
                inbox.clone(),
                clock.clone(),
                stop.0.subscribe(),
            );
            let faults_handle = runner.faults.clone();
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
            let mut deferred_once: BTreeSet<MessageId> = BTreeSet::new();
            let mut hanging_ids: BTreeSet<MessageId> = BTreeSet::new();
            let mut hanging_sessions: BTreeSet<u8> = BTreeSet::new();
            let mut held_until_stop: Vec<HeldOffer> = Vec::new();
            let mut arrival_sent = false;

            let mut mark = next_mark_after(clock.now());
            for mark_idx in 0..4 {
                clock.advance_to(mark).unwrap();
                let mut offered_this_mark: BTreeSet<MessageId> = BTreeSet::new();
                let mut per_session_in_mark: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
                let mut sessions_in_mark: BTreeSet<u8> = BTreeSet::new();

                // Inject an arriving offer mid-run on mark 0 while lines are actively running
                // and holding the shared session-store lock. It must complete without clock move.
                let arriving_handle = if arrive_mid_run && !arrival_sent && mark_idx == 0 {
                    arrival_sent = true;
                    let arrive_target = session("s3");
                    let arrive_record = wake_msg(90, &arrive_target, clock.utc_now());
                    msg_session.insert(arrive_record.message_id.clone(), 3);
                    msg_rank.insert(arrive_record.message_id.clone(), 100);
                    msg_plan.insert(
                        arrive_record.message_id.clone(),
                        (GenOutcome::Accepted, GenOutcome::Accepted),
                    );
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
                let target_mark_count = mark_idx + 1;
                loop {
                    let mut wave = Vec::new();
                    while let Ok(offer) = rx.try_recv() {
                        wave.push(offer);
                    }
                    if wave.is_empty() {
                        let done = {
                            let f = faults_handle.lock().unwrap();
                            f.marks_started >= target_mark_count
                                && f.running_lines <= hanging_sessions.len()
                        };
                        if done {
                            if let Ok(offer) = rx.try_recv() {
                                wave.push(offer);
                            } else {
                                break;
                            }
                        } else {
                            tokio::task::yield_now().await;
                            continue;
                        }
                    }
                    for offer in wave {
                        let id = offer.request.message_id.clone();
                        let sess = msg_session[&id];
                        assert!(
                            !hanging_sessions.contains(&sess),
                            "session {sess} already has a handover in flight"
                        );
                        assert!(
                            offered_this_mark.insert(id.clone()),
                            "waiting wake {id} offered more than once within one mark"
                        );
                        assert!(
                            !finalized.contains(&id),
                            "a non-deferred wake must never be submitted twice: {id}"
                        );
                        sessions_in_mark.insert(sess);
                        let ranks = per_session_in_mark.entry(sess).or_default();
                        let rank = msg_rank[&id];
                        if let Some(&prev) = ranks.last() {
                            assert!(
                                rank > prev,
                                "session {sess} broke arrival order within a mark: {prev} then {rank}"
                            );
                            counts_ref
                                .within_mark_chains
                                .fetch_add(1, Ordering::Relaxed);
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
                                deferred_once.insert(id);
                                offer
                                    .complete
                                    .send(Ok(WakeHandoverOutcome::Deferred))
                                    .unwrap();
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
                }
                if sessions_in_mark.len() >= 2
                    || (!sessions_in_mark.is_empty() && !hanging_sessions.is_empty())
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
                mark = next_mark_after(mark);
            }

            stop.request();
            task.await.unwrap();
            {
                let f = faults_handle.lock().unwrap();
                counts_ref
                    .claim_fail_before
                    .fetch_add(f.claim_fail_before_hits, Ordering::Relaxed);
                counts_ref
                    .claim_fail_after
                    .fetch_add(f.claim_fail_after_hits, Ordering::Relaxed);
                counts_ref
                    .save_fail_before
                    .fetch_add(f.save_fail_before_hits, Ordering::Relaxed);
                counts_ref
                    .save_fail_after
                    .fetch_add(f.save_fail_after_hits, Ordering::Relaxed);
            }
            drop(held_until_stop);
            drop(inbox);

            let reopened = InboxStore::new(MachineLocalStore::open(&db_path).await.unwrap());
            let reopened_inbox = test_inbox(reopened, machine(), clock.clone());
            let stop2 = CustodyStop::new();
            let (tx2, mut rx2) = mpsc::unbounded_channel();
            let runner2 = WakeHandoverRunner::new(
                Some(Arc::new(SharedLockGatePort {
                    store_lock: Arc::new(AsyncMutex::new(())),
                    tx: tx2,
                })),
                reopened_inbox.clone(),
                clock.clone(),
                stop2.0.subscribe(),
            );
            let task2 = tokio::spawn(async move {
                runner2
                    .run(|error| panic!("restarted runner error: {error}"))
                    .await;
            });
            wait_no_writing(&reopened_inbox, &BTreeSet::new()).await;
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

    let acc = counts.accepted.load(Ordering::Relaxed);
    let rfs = counts.refused.load(Ordering::Relaxed);
    let def = counts.deferred.load(Ordering::Relaxed);
    let unc = counts.uncertain.load(Ordering::Relaxed);
    let stp = counts.stopped_in_flight.load(Ordering::Relaxed);
    let conc = counts.concurrent_marks.load(Ordering::Relaxed);
    let chains = counts.within_mark_chains.load(Ordering::Relaxed);
    let cf_pre = counts.claim_fail_before.load(Ordering::Relaxed);
    let cf_post = counts.claim_fail_after.load(Ordering::Relaxed);
    let sf_pre = counts.save_fail_before.load(Ordering::Relaxed);
    let sf_post = counts.save_fail_after.load(Ordering::Relaxed);
    let arrived = counts.arriving_offers.load(Ordering::Relaxed);
    eprintln!(
        "hegel wake_handover seed={SEED:#x} counts: accepted={acc} refused={rfs} deferred={def} uncertain={unc} stopped_in_flight={stp} concurrent_marks={conc} within_mark_chains={chains} claim_fail_before={cf_pre} claim_fail_after={cf_post} save_fail_before={sf_pre} save_fail_after={sf_post} arriving_offers={arrived}"
    );
    assert!(
        acc > 0
            && rfs > 0
            && def > 0
            && unc > 0
            && stp > 0
            && conc > 0
            && chains > 0
            && cf_pre > 0
            && cf_post > 0
            && sf_pre > 0
            && sf_post > 0
            && arrived > 0
    );
}
