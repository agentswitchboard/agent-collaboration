#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Handover of a kept wake to one local harness session.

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
    custody_link::CustodyLink,
    custody_operator::inbox_scan,
    custody_run_group::{CustodyRunState, wait_for_stop},
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    flush_marks::next_mark_after,
    offer_taker::SharedRecipientInbox,
    recipient_inbox::InboxCustodyError,
};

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

#[derive(Clone, Copy)]
struct WakeSettlement {
    expected: WakeHandoff,
    next: WakeHandoff,
}

pub(super) struct WakeHandoverRunner {
    port: Option<Arc<dyn WakeDeliveryPort>>,
    inbox: SharedRecipientInbox,
    clock: Arc<dyn RuntimeClock>,
    stop: watch::Receiver<CustodyRunState>,
    first_mark: runtime_primitives::SyncTime,
    unsettled: Vec<(MessageId, WakeSettlement)>,
}

impl WakeHandoverRunner {
    pub(super) fn from_custody(
        custody: &CustodyLink,
        stop: watch::Receiver<CustodyRunState>,
    ) -> Self {
        Self {
            port: custody.wake_delivery_port.clone(),
            inbox: custody.inbox.clone(),
            clock: custody.clock.clone(),
            stop,
            first_mark: next_mark_after(custody.clock.now()),
            unsettled: Vec::new(),
        }
    }

    pub(super) async fn run(mut self, sink: &dyn CustodyEventSink) {
        let Some(port) = self.port.take() else {
            return;
        };
        let mut mark = self.first_mark;
        if let Ok(rows) = self.scan(sink).await {
            for row in rows {
                if matches!(row.handoff, WakeHandoff::Writing { .. }) {
                    self.settle(
                        row.message_id,
                        WakeSettlement {
                            expected: row.handoff,
                            next: WakeHandoff::NotKnown,
                        },
                        sink,
                    )
                    .await;
                }
            }
        }
        loop {
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => return,
                () = self.clock.sleep_until(self.clock.wall_deadline(mark)) => {}
            }
            let now = self.clock.now();
            if now < mark {
                continue;
            }
            let following = next_mark_after(mark);
            if now < following && !self.visit_mark(port.as_ref(), following, sink).await {
                return;
            }
            mark = next_mark_after(now);
        }
    }

    /// Returns false when custody is stopping. Each candidate gets a share of the minute.
    async fn visit_mark(
        &mut self,
        port: &dyn WakeDeliveryPort,
        following: runtime_primitives::SyncTime,
        sink: &dyn CustodyEventSink,
    ) -> bool {
        for (id, settlement) in std::mem::take(&mut self.unsettled) {
            self.settle(id, settlement, sink).await;
        }
        let Ok(rows) = self.scan(sink).await else {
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
            let share = end.saturating_duration_since(now)
                / u32::try_from(count - index).unwrap_or(u32::MAX);
            let deadline = now.after(share);
            let claim = WakeHandoff::Writing {
                attempt: NoticeAttemptId::mint(self.clock.utc_now()),
            };
            match self.compare(&row.message_id, row.handoff, claim).await {
                Ok(HandoffCommit::Committed) => {}
                Ok(HandoffCommit::ChangedSinceRead) => continue,
                Err(error) => {
                    report(sink, error);
                    continue;
                }
            }
            // A claim is durable before the port can write. If we lose the answer, only
            // an explicit Deferred can reopen it for another offer.
            let request = WakeDeliveryRequest {
                message_id: row.message_id.clone(),
                wake_id: row.wake_id,
                target: row.target,
                text: row.text,
                delivery: row.delivery,
                generation_guard: row.generation_guard,
            };
            let outcome = tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => return false,
                () = self.clock.sleep_until(deadline) => Err(WakeHandoverUncertain),
                answer = port.deliver_wake(request) => answer,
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
                    expected: claim,
                    next,
                },
                sink,
            )
            .await;
        }
        true
    }

    async fn scan(&self, sink: &dyn CustodyEventSink) -> Result<Vec<WakeHandoffRow>, ()> {
        let mut inbox = self.inbox.lock().await;
        match inbox.store.scan_wake_handoffs().await {
            Ok(scan) => Ok(inbox_scan(scan, &mut inbox.operator_events)),
            Err(error) => {
                report(sink, error);
                Err(())
            }
        }
    }

    async fn compare(
        &self,
        id: &MessageId,
        expected: WakeHandoff,
        next: WakeHandoff,
    ) -> Result<HandoffCommit, InboxStoreError> {
        self.inbox
            .lock()
            .await
            .store
            .compare_and_set_wake_handoff(id, expected, next, self.clock.utc_now())
            .await
    }

    async fn settle(
        &mut self,
        id: MessageId,
        settlement: WakeSettlement,
        sink: &dyn CustodyEventSink,
    ) {
        if let Err(error) = self
            .compare(&id, settlement.expected, settlement.next)
            .await
        {
            self.unsettled.push((id, settlement));
            report(sink, error);
        }
    }
}

fn report(sink: &dyn CustodyEventSink, error: InboxStoreError) {
    sink.record_event(CustodyTaskEvent::Failed(
        InboxCustodyError::Store(error).into(),
    ));
}
