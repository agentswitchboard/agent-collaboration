#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Handover of a kept wake to one local harness session.

use std::time::Duration;
use std::{future::Future, pin::Pin, sync::Arc};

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

type ReportFailure<'report> = &'report mut (dyn FnMut(InboxCustodyError) + Send);

pub(super) struct WakeHandoverRunner {
    port: Option<Arc<dyn WakeDeliveryPort>>,
    inbox: SharedRecipientInbox,
    clock: Arc<dyn RuntimeClock>,
    stop: watch::Receiver<CustodyRunState>,
    first_mark: runtime_primitives::SyncTime,
    unsettled: Vec<(MessageId, WakeSettlement)>,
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
            unsettled: Vec::new(),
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
        if let Ok(rows) = self.scan(&mut report).await {
            for row in rows {
                if matches!(row.handoff, WakeHandoff::Writing { .. }) {
                    self.settle(
                        row.message_id,
                        WakeSettlement {
                            target: row.target,
                            expected: row.handoff,
                            next: WakeHandoff::NotKnown,
                        },
                        &mut report,
                    )
                    .await;
                }
            }
        }
        loop {
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => break,
                () = self.clock.sleep_until(self.clock.wall_deadline(mark)) => {}
            }
            let now = self.clock.now();
            if now < mark {
                continue;
            }
            let following = next_mark_after(mark);
            if now < following && !self.visit_mark(port.as_ref(), following, &mut report).await {
                break;
            }
            mark = next_mark_after(now);
        }
        self.drain_unsettled_on_stop(&mut report).await;
    }

    /// Returns false when custody is stopping. Each candidate gets a share of the minute.
    async fn visit_mark(
        &mut self,
        port: &dyn WakeDeliveryPort,
        following: runtime_primitives::SyncTime,
        report: ReportFailure<'_>,
    ) -> bool {
        for (id, settlement) in std::mem::take(&mut self.unsettled) {
            self.settle(id, settlement, report).await;
        }
        let Ok(rows) = self.scan(report).await else {
            return true;
        };
        let waiting: Vec<_> = rows
            .into_iter()
            .filter(|row| row.handoff == WakeHandoff::Waiting)
            .collect();
        let count = waiting.len();
        let end = self.clock.wall_deadline(following);
        for (index, row) in waiting.into_iter().enumerate() {
            let now = self.clock.monotonic_now();
            if now >= end {
                break;
            }
            if self.stop.borrow().stopped {
                return false;
            }
            #[cfg(test)]
            if let Some((arrived, release)) = self.before_claim.take() {
                let _ = arrived.send(());
                let _ = release.await;
            }
            let share = end.saturating_duration_since(now)
                / u32::try_from(count - index).unwrap_or(u32::MAX);
            let deadline = now.after(share);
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
                    report(error.into());
                    continue;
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
            if self.clock.monotonic_now() >= deadline {
                self.settle(row.message_id, reopen, report).await;
                continue;
            }
            // A claim is durable before the port can write. If we lose the answer, only
            // an explicit Deferred can reopen it for another offer.
            let target = row.target.clone();
            let request = WakeDeliveryRequest {
                message_id: row.message_id.clone(),
                wake_id: row.wake_id,
                target: row.target,
                text: row.text,
                delivery: row.delivery,
                generation_guard: row.generation_guard,
            };
            let mut port_polled = false;
            let outcome = tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => {
                    if !port_polled {
                        self.settle_before_stop(&row.message_id, reopen, report).await;
                    }
                    return false;
                },
                () = self.clock.sleep_until(deadline) => {
                    if port_polled { Err(WakeHandoverUncertain) } else { Ok(WakeHandoverOutcome::Deferred) }
                },
                answer = async {
                    port_polled = true;
                    port.deliver_wake(request).await
                } => answer,
            };
            let next = match outcome {
                Ok(WakeHandoverOutcome::Accepted { accepted_at }) => WakeHandoff::Seen {
                    completed_at: accepted_at,
                    receipt: HandoffReceiptState::Owed,
                },
                Ok(WakeHandoverOutcome::Refused(reason)) => WakeHandoff::Refused {
                    reason,
                    receipt: HandoffReceiptState::Owed,
                },
                Ok(WakeHandoverOutcome::Deferred) => WakeHandoff::Waiting,
                Err(WakeHandoverUncertain) => WakeHandoff::NotKnown,
            };
            self.settle(
                row.message_id,
                WakeSettlement {
                    target,
                    expected: claim,
                    next,
                },
                report,
            )
            .await;
        }
        true
    }

    async fn scan(&self, report: ReportFailure<'_>) -> Result<Vec<WakeHandoffRow>, ()> {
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
    ) {
        if let Err(error) = self.apply_settlement(&id, &settlement).await {
            self.unsettled.push((id, settlement));
            report(error.into());
        }
    }
}

#[cfg(all(test, debug_assertions))]
#[path = "wake_handover_test.rs"]
mod tests;
