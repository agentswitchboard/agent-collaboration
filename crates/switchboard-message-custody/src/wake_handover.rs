#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Handover of kept wakes to local harness sessions, one in flight per session and side by side
//! across sessions without an artificial per-mark deadline.

use std::{
    collections::{BTreeMap, VecDeque},
    future::{Future, poll_fn},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    time::Duration,
};

use router_clock::RuntimeClock;
use switchboard_machine_core_store::{
    HandoffCommit, HandoffReceiptState, InboxStoreError, NoticeAttemptId, WakeHandoff,
    WakeHandoffRow,
};
use tokio::sync::watch;
use workspace_ids::{CentralSessionId, MessageId, SessionRef, WakeId};
pub use workspace_model::central_mail::{MessageDelivery, MessageRefusal};
use workspace_model::{PostText, Timestamp};

use crate::{
    custody_operator::inbox_scan,
    custody_run_group::{CustodyRunState, wait_for_stop},
    flush_marks::next_mark_after,
    offer_taker::SharedRecipientInbox,
    recipient_inbox::InboxCustodyError,
};

const REOPEN_RETRY_LIMIT: usize = 5;
const REOPEN_RETRY_BACKOFF: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeDeliveryRequest {
    pub message_id: MessageId,
    pub wake_id: WakeId,
    pub target: SessionRef,
    pub text: PostText,
    pub delivery: MessageDelivery,
    pub generation_guard: Option<CentralSessionId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeHandoverOutcome {
    Accepted {
        accepted_at: Timestamp,
    },
    Refused(MessageRefusal),
    /// The harness definitely did not take the wake. It can be offered again.
    Deferred,
}

/// The call may have taken effect. Custody preserves the claim and suppresses another offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeHandoverUncertain;

pub type WakeDeliveryFuture<'call> = Pin<
    Box<dyn Future<Output = Result<WakeHandoverOutcome, WakeHandoverUncertain>> + Send + 'call>,
>;

pub trait WakeDeliveryPort: Send + Sync {
    /// Resolve the address to exactly one current session before submitting the wake.
    /// A present generation guard must match that session's active Central registration.
    /// A known mismatch is `UnknownSession`; a temporarily unavailable lookup can defer.
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_>;
}

#[derive(Clone)]
struct WakeSettlement {
    target: SessionRef,
    expected: WakeHandoff,
    next: WakeHandoff,
}

struct ActiveClaim {
    target: SessionRef,
    reopen: WakeSettlement,
    port_polled: Arc<AtomicBool>,
}

struct CompletedHandover {
    message_id: MessageId,
    target: SessionRef,
    claim: WakeHandoff,
    outcome: Result<WakeHandoverOutcome, WakeHandoverUncertain>,
}

type InFlightHandover = Pin<Box<dyn Future<Output = CompletedHandover> + Send>>;
type ReportFailure<'report> = &'report mut (dyn FnMut(InboxCustodyError) + Send);

#[derive(Default)]
struct InFlightHandovers {
    futures: Vec<InFlightHandover>,
}

impl InFlightHandovers {
    fn is_empty(&self) -> bool {
        self.futures.is_empty()
    }

    fn push(&mut self, future: InFlightHandover) {
        self.futures.push(future);
    }

    async fn next(&mut self) -> Option<CompletedHandover> {
        if self.futures.is_empty() {
            return None;
        }
        poll_fn(|cx| {
            let mut ready = None;
            for (index, future) in self.futures.iter_mut().enumerate() {
                if let Poll::Ready(done) = future.as_mut().poll(cx) {
                    ready = Some((index, done));
                    break;
                }
            }
            if let Some((index, done)) = ready {
                drop(self.futures.swap_remove(index));
                Poll::Ready(Some(done))
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

pub(super) struct WakeHandoverRunner {
    port: Option<Arc<dyn WakeDeliveryPort>>,
    inbox: SharedRecipientInbox,
    clock: Arc<dyn RuntimeClock>,
    stop: watch::Receiver<CustodyRunState>,
    first_mark: runtime_primitives::SyncTime,
    startup_recovery_done: bool,
    unsettled: Vec<(MessageId, WakeSettlement)>,
    #[cfg(test)]
    scan_failure: Option<InboxStoreError>,
    #[cfg(test)]
    reopen_failure: Option<InboxStoreError>,
    #[cfg(test)]
    before_claim: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
}

impl WakeHandoverRunner {
    pub(super) fn new(
        port: Option<Arc<dyn WakeDeliveryPort>>,
        inbox: SharedRecipientInbox,
        clock: Arc<dyn RuntimeClock>,
        stop: watch::Receiver<CustodyRunState>,
    ) -> Self {
        let first_mark = next_mark_after(clock.now());
        Self {
            port,
            inbox,
            clock,
            stop,
            first_mark,
            startup_recovery_done: false,
            unsettled: Vec::new(),
            #[cfg(test)]
            scan_failure: None,
            #[cfg(test)]
            reopen_failure: None,
            #[cfg(test)]
            before_claim: None,
        }
    }

    pub(super) async fn run(mut self, mut report: impl FnMut(InboxCustodyError) + Send) {
        let Some(port) = self.port.take() else {
            return;
        };
        let mut mark = self.first_mark;
        self.recover_writing(&mut report).await;

        let mut in_flight = InFlightHandovers::default();
        let mut active_claims: BTreeMap<MessageId, ActiveClaim> = BTreeMap::new();
        let mut queued_by_session: BTreeMap<SessionRef, VecDeque<WakeHandoffRow>> = BTreeMap::new();

        loop {
            let mark_sleep = self.clock.sleep_until(self.clock.wall_deadline(mark));
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => break,
                Some(done) = in_flight.next(), if !in_flight.is_empty() => {
                    active_claims.remove(&done.message_id);
                    let target = done.target.clone();
                    let saved = self.finish_handover(done, &mut report).await;
                    if saved
                        && !self
                            .start_next_for_session(
                                &target,
                                &port,
                                &mut queued_by_session,
                                &mut in_flight,
                                &mut active_claims,
                                &mut report,
                            )
                            .await
                    {
                        break;
                    }
                }
                () = mark_sleep => {
                    let now = self.clock.now();
                    if now < mark {
                        continue;
                    }
                    if !self
                        .start_mark_handovers(
                            &port,
                            &mut queued_by_session,
                            &mut in_flight,
                            &mut active_claims,
                            &mut report,
                        )
                        .await
                    {
                        break;
                    }
                    mark = next_mark_after(now);
                }
            }
        }

        // Drop all in-flight futures before inspecting `port_polled` so no future can start
        // touching the port after we decide to reopen its claim.
        drop(in_flight);
        for (message_id, claim) in active_claims {
            if !claim.port_polled.load(Ordering::Acquire) {
                self.settle_before_stop(&message_id, claim.reopen, &mut report)
                    .await;
            }
        }
        self.drain_unsettled_on_stop(&mut report).await;
    }

    async fn recover_writing(&mut self, report: ReportFailure<'_>) {
        let Ok(rows) = self.scan(report).await else {
            return;
        };
        for row in rows {
            if matches!(row.handoff, WakeHandoff::Writing { .. }) {
                self.settle(
                    row.message_id,
                    WakeSettlement {
                        target: row.target,
                        expected: row.handoff,
                        next: WakeHandoff::NotKnown {
                            receipt: HandoffReceiptState::Owed,
                        },
                    },
                    report,
                )
                .await;
            }
        }
        self.startup_recovery_done = true;
    }

    async fn flush_unsettled(&mut self, report: ReportFailure<'_>) {
        for (id, settlement) in std::mem::take(&mut self.unsettled) {
            self.settle(id, settlement, report).await;
        }
    }

    fn session_is_busy(
        &self,
        target: &SessionRef,
        active_claims: &BTreeMap<MessageId, ActiveClaim>,
    ) -> bool {
        active_claims.values().any(|claim| &claim.target == target)
            || self
                .unsettled
                .iter()
                .any(|(_, settlement)| &settlement.target == target)
    }

    /// Returns false when custody is stopping. Replaces each session's waiting line from a fresh
    /// scan and starts the first wake of every idle target session, without an artificial share.
    async fn start_mark_handovers(
        &mut self,
        port: &Arc<dyn WakeDeliveryPort>,
        queued_by_session: &mut BTreeMap<SessionRef, VecDeque<WakeHandoffRow>>,
        in_flight: &mut InFlightHandovers,
        active_claims: &mut BTreeMap<MessageId, ActiveClaim>,
        report: ReportFailure<'_>,
    ) -> bool {
        self.flush_unsettled(report).await;
        if !self.startup_recovery_done {
            self.recover_writing(report).await;
            if !self.startup_recovery_done {
                return true;
            }
        }
        let Ok(rows) = self.scan(report).await else {
            return true;
        };
        queued_by_session.clear();
        for row in rows
            .into_iter()
            .filter(|row| row.handoff == WakeHandoff::Waiting)
        {
            queued_by_session
                .entry(row.target.clone())
                .or_default()
                .push_back(row);
        }
        let sessions: Vec<SessionRef> = queued_by_session.keys().cloned().collect();
        for target in sessions {
            if !self
                .start_next_for_session(
                    &target,
                    port,
                    queued_by_session,
                    in_flight,
                    active_claims,
                    report,
                )
                .await
            {
                return false;
            }
        }
        true
    }

    /// Starts the next queued wake for `target` when it is not busy. Returns false when stopping.
    async fn start_next_for_session(
        &mut self,
        target: &SessionRef,
        port: &Arc<dyn WakeDeliveryPort>,
        queued_by_session: &mut BTreeMap<SessionRef, VecDeque<WakeHandoffRow>>,
        in_flight: &mut InFlightHandovers,
        active_claims: &mut BTreeMap<MessageId, ActiveClaim>,
        report: ReportFailure<'_>,
    ) -> bool {
        if self.session_is_busy(target, active_claims) {
            return true;
        }
        while let Some(row) = pop_next_for_session(queued_by_session, target) {
            if self.stop.borrow().stopped {
                return false;
            }
            #[cfg(test)]
            if let Some((arrived, release)) = self.before_claim.take() {
                let _ = arrived.send(());
                let _ = release.await;
            }
            let claim = WakeHandoff::Writing {
                attempt: NoticeAttemptId::mint(self.clock.utc_now()),
            };
            match self
                .compare(&row.message_id, &row.target, row.handoff, claim)
                .await
            {
                Ok(HandoffCommit::Committed) => {}
                Ok(HandoffCommit::ChangedSinceRead) => continue,
                Err(error) => {
                    queued_by_session.remove(target);
                    report(error.into());
                    return true;
                }
            }
            let reopen = WakeSettlement {
                target: row.target.clone(),
                expected: claim,
                next: WakeHandoff::Waiting,
            };
            if self.stop.borrow().stopped {
                self.settle_before_stop(&row.message_id, reopen, report)
                    .await;
                return false;
            }
            let port_polled = Arc::new(AtomicBool::new(false));
            let message_id = row.message_id.clone();
            let row_target = row.target.clone();
            active_claims.insert(
                message_id.clone(),
                ActiveClaim {
                    target: row_target.clone(),
                    reopen,
                    port_polled: Arc::clone(&port_polled),
                },
            );
            let port = Arc::clone(port);
            let request = WakeDeliveryRequest {
                message_id: row.message_id,
                wake_id: row.wake_id,
                target: row.target,
                text: row.text,
                delivery: row.delivery,
                generation_guard: row.generation_guard,
            };
            in_flight.push(Box::pin(async move {
                port_polled.store(true, Ordering::Release);
                let outcome = port.deliver_wake(request).await;
                CompletedHandover {
                    message_id,
                    target: row_target,
                    claim,
                    outcome,
                }
            }));
            return true;
        }
        true
    }

    /// Returns true once the outcome is settled (not held in `unsettled`).
    async fn finish_handover(
        &mut self,
        done: CompletedHandover,
        report: ReportFailure<'_>,
    ) -> bool {
        let next = match done.outcome {
            Ok(WakeHandoverOutcome::Accepted { accepted_at }) => WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            },
            Ok(WakeHandoverOutcome::Refused(reason)) => WakeHandoff::Refused {
                reason,
                receipt: HandoffReceiptState::Owed,
            },
            Ok(WakeHandoverOutcome::Deferred) => WakeHandoff::Waiting,
            Err(WakeHandoverUncertain) => WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            },
        };
        self.settle(
            done.message_id,
            WakeSettlement {
                target: done.target,
                expected: done.claim,
                next,
            },
            report,
        )
        .await
    }

    async fn scan(&mut self, report: ReportFailure<'_>) -> Result<Vec<WakeHandoffRow>, ()> {
        #[cfg(test)]
        if let Some(error) = self.scan_failure.take() {
            report(error.into());
            return Err(());
        }
        let mut inbox = self.inbox.lock().await;
        match inbox.store.scan_unfinished_wake_handoffs().await {
            Ok(scan) => Ok(inbox_scan(scan, &mut inbox.operator_events)),
            Err(error) => {
                report(error.into());
                Err(())
            }
        }
    }

    async fn compare(
        &self,
        id: &MessageId,
        expected_target: &SessionRef,
        expected: WakeHandoff,
        next: WakeHandoff,
    ) -> Result<HandoffCommit, InboxStoreError> {
        self.inbox
            .lock()
            .await
            .store
            .compare_and_set_wake_handoff(id, expected_target, expected, next, self.clock.utc_now())
            .await
    }

    async fn drain_unsettled_on_stop(&mut self, report: ReportFailure<'_>) {
        for (id, settlement) in std::mem::take(&mut self.unsettled) {
            self.settle_before_stop(&id, settlement, report).await;
        }
    }

    async fn settle_before_stop(
        &mut self,
        id: &MessageId,
        settlement: WakeSettlement,
        report: ReportFailure<'_>,
    ) {
        for retry in 0..=REOPEN_RETRY_LIMIT {
            match self.apply_settlement(id, &settlement).await {
                Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => return,
                Err(error) => report(error.into()),
            }
            if retry < REOPEN_RETRY_LIMIT {
                self.clock.sleep_for(REOPEN_RETRY_BACKOFF).await;
            }
        }
    }

    async fn apply_settlement(
        &mut self,
        id: &MessageId,
        settlement: &WakeSettlement,
    ) -> Result<HandoffCommit, InboxStoreError> {
        #[cfg(test)]
        if settlement.next == WakeHandoff::Waiting
            && let Some(error) = self.reopen_failure.take()
        {
            return Err(error);
        }
        self.compare(id, &settlement.target, settlement.expected, settlement.next)
            .await
    }

    async fn settle(
        &mut self,
        id: MessageId,
        settlement: WakeSettlement,
        report: ReportFailure<'_>,
    ) -> bool {
        match self.apply_settlement(&id, &settlement).await {
            Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => true,
            Err(error) => {
                self.unsettled.push((id, settlement));
                report(error.into());
                false
            }
        }
    }
}

fn pop_next_for_session(
    queued_by_session: &mut BTreeMap<SessionRef, VecDeque<WakeHandoffRow>>,
    target: &SessionRef,
) -> Option<WakeHandoffRow> {
    let row = queued_by_session.get_mut(target)?.pop_front();
    if queued_by_session
        .get(target)
        .is_some_and(VecDeque::is_empty)
    {
        queued_by_session.remove(target);
    }
    row
}

#[cfg(test)]
#[path = "wake_handover_test.rs"]
mod tests;
