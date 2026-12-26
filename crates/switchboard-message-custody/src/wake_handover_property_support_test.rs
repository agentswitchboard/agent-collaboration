//! Support types and reach counters for `wake_handover_property_test.rs`.

use std::{
    collections::BTreeSet,
    future::{Future, ready},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use router_clock::ManualClock;
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::WakeHandoff;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use workspace_ids::{MessageId, SessionId};

use super::super::super::super::*;
use super::super::HeldOffer;
use crate::recipient_sessions::{
    DeliveryKind, RecipientSessionAnswer, RecipientSessionDirectory, SavedDelivery,
    SavedDeliveryRead,
};

pub(super) struct SharedLockDirectory {
    pub(super) store_lock: Arc<AsyncMutex<()>>,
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

pub(super) struct TimedHeldOffer {
    pub(super) offer: HeldOffer,
    pub(super) offered_at: SyncTime,
    pub(super) line_gen: usize,
}

pub(super) struct SharedLockGatePort {
    pub(super) clock: Arc<ManualClock>,
    pub(super) faults: Arc<std::sync::Mutex<TestFaults>>,
    pub(super) store_lock: Arc<AsyncMutex<()>>,
    pub(super) tx: mpsc::UnboundedSender<TimedHeldOffer>,
}

impl WakeDeliveryPort for SharedLockGatePort {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(async move {
            let guard = self.store_lock.lock().await;
            tokio::task::yield_now().await;
            drop(guard);
            let offered_at = self.clock.now();
            let line_gen = self
                .faults
                .lock()
                .ok()
                .and_then(|f| f.line_generations.get(&request.target).copied())
                .unwrap_or(0);
            let (complete, outcome) = oneshot::channel();
            let _ = self.tx.send(TimedHeldOffer {
                offer: HeldOffer { request, complete },
                offered_at,
                line_gen,
            });
            match outcome.await {
                Ok(answer) => answer,
                Err(_) => Err(WakeHandoverUncertain),
            }
        })
    }
}

pub(super) async fn wait_no_writing(inbox: &SharedRecipientInbox, exclude: &BTreeSet<MessageId>) {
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
pub(super) struct PropertyCounts {
    pub(super) accepted: AtomicUsize,
    pub(super) refused: AtomicUsize,
    pub(super) deferred: AtomicUsize,
    pub(super) deferred_twice: AtomicUsize,
    pub(super) uncertain: AtomicUsize,
    pub(super) stopped_in_flight: AtomicUsize,
    pub(super) concurrent_marks: AtomicUsize,
    pub(super) within_mark_chains: AtomicUsize,
    pub(super) claim_fail_before: AtomicUsize,
    pub(super) claim_fail_after: AtomicUsize,
    pub(super) save_fail_before: AtomicUsize,
    pub(super) save_fail_after: AtomicUsize,
    pub(super) arriving_offers: AtomicUsize,
    pub(super) marks_between_save_and_exit: AtomicUsize,
}

impl PropertyCounts {
    pub(super) fn assert_all_reached(&self, seed: u64) {
        let pairs = [
            ("accepted", self.accepted.load(Ordering::Relaxed)),
            ("refused", self.refused.load(Ordering::Relaxed)),
            ("deferred", self.deferred.load(Ordering::Relaxed)),
            (
                "deferred_twice",
                self.deferred_twice.load(Ordering::Relaxed),
            ),
            ("uncertain", self.uncertain.load(Ordering::Relaxed)),
            (
                "stopped_in_flight",
                self.stopped_in_flight.load(Ordering::Relaxed),
            ),
            (
                "concurrent_marks",
                self.concurrent_marks.load(Ordering::Relaxed),
            ),
            (
                "within_mark_chains",
                self.within_mark_chains.load(Ordering::Relaxed),
            ),
            (
                "claim_fail_before",
                self.claim_fail_before.load(Ordering::Relaxed),
            ),
            (
                "claim_fail_after",
                self.claim_fail_after.load(Ordering::Relaxed),
            ),
            (
                "save_fail_before",
                self.save_fail_before.load(Ordering::Relaxed),
            ),
            (
                "save_fail_after",
                self.save_fail_after.load(Ordering::Relaxed),
            ),
            (
                "arriving_offers",
                self.arriving_offers.load(Ordering::Relaxed),
            ),
            (
                "marks_between_save_and_exit",
                self.marks_between_save_and_exit.load(Ordering::Relaxed),
            ),
        ];
        let summary = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("hegel wake_handover seed={seed:#x} counts: {summary}");
        for (name, count) in pairs {
            assert!(count > 0, "expected reach count {name} > 0");
        }
    }
}
