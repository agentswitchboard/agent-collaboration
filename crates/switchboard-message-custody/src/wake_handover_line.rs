#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Per-session wake handover line task: owns claim, port delivery, and outcome save for one
//! target session so no handover ever stalls behind another session or the runner's own locks.

use std::{collections::VecDeque, future::Future, pin::Pin, sync::Arc, time::Duration};

use router_clock::RuntimeClock;
use switchboard_machine_core_store::{
    HandoffCommit, HandoffReceiptState, InboxStoreError, NoticeAttemptId, WakeHandoff,
    WakeHandoffRow,
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{CentralSessionId, MessageId, SessionRef, WakeId};
pub use workspace_model::central_mail::{MessageDelivery, MessageRefusal};
use workspace_model::{PostText, Timestamp};

use crate::{
    custody_operator::inbox_scan,
    custody_run_group::{CustodyRunState, wait_for_stop},
    offer_taker::SharedRecipientInbox,
    recipient_inbox::InboxCustodyError,
};

pub(super) const REOPEN_RETRY_LIMIT: usize = 5;
pub(super) const REOPEN_RETRY_BACKOFF: Duration = Duration::from_millis(50);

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
    /// A native turn ended on a backend that cannot queue while busy.
    fn wake_rescan(&self) -> Option<Arc<tokio::sync::Notify>> {
        None
    }
    /// Resolve the address to exactly one current session before submitting the wake.
    /// A present generation guard must match that session's active Central registration.
    /// A known mismatch is `UnknownSession`; a temporarily unavailable lookup can defer.
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_>;
}

#[derive(Clone)]
pub(super) struct WakeSettlement {
    pub(super) target: SessionRef,
    pub(super) expected: WakeHandoff,
    pub(super) next: WakeHandoff,
}

pub(super) struct LineOutcome {
    pub(super) target: SessionRef,
    pub(super) unsettled: VecDeque<(MessageId, WakeSettlement)>,
}

#[derive(Clone)]
pub(super) struct LineContext {
    pub(super) port: Arc<dyn WakeDeliveryPort>,
    pub(super) inbox: SharedRecipientInbox,
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) stop: watch::Receiver<CustodyRunState>,
    pub(super) error_tx: mpsc::UnboundedSender<InboxCustodyError>,
    #[cfg(test)]
    pub(super) faults: Arc<std::sync::Mutex<TestFaults>>,
}

#[cfg(test)]
pub(super) enum ClaimFault {
    BeforeWrite(InboxStoreError),
    AfterWrite(InboxStoreError),
}

#[cfg(test)]
pub(super) enum SaveFault {
    BeforeWrite(InboxStoreError),
    AfterWrite(InboxStoreError),
    ReopenOnly(InboxStoreError),
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct TestFaults {
    pub(super) before_claim: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    pub(super) after_claim: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    pub(super) before_save: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    pub(super) after_save: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    pub(super) claim_faults: VecDeque<ClaimFault>,
    pub(super) save_faults: VecDeque<SaveFault>,
    pub(super) scan_failures: VecDeque<InboxStoreError>,
    pub(super) marks_started: usize,
    pub(super) running_lines: usize,
    pub(super) line_exits: usize,
    pub(super) line_generations: std::collections::BTreeMap<SessionRef, usize>,
    pub(super) open_save_sessions: std::collections::BTreeSet<SessionRef>,
    pub(super) claim_fail_before_hits: usize,
    pub(super) claim_fail_after_hits: usize,
    pub(super) save_fail_before_hits: usize,
    pub(super) save_fail_after_hits: usize,
}

pub(super) async fn run_session_line(
    mut ctx: LineContext,
    target: SessionRef,
    mut open_saves: VecDeque<(MessageId, WakeSettlement)>,
    mut line: VecDeque<WakeHandoffRow>,
) -> LineOutcome {
    let mut restored_waiting = false;
    while let Some((id, settlement)) = open_saves.pop_front() {
        match apply_save(&ctx, &id, &settlement).await {
            Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => {
                if settlement.next == WakeHandoff::Waiting {
                    restored_waiting = true;
                }
            }
            Err(error) => {
                report_error(&ctx, error.into());
                if ctx.stop.borrow().stopped {
                    retry_settle_before_stop(&ctx, &id, &settlement, 1).await;
                } else {
                    open_saves.push_front((id, settlement));
                    return LineOutcome {
                        target,
                        unsettled: open_saves,
                    };
                }
            }
        }
    }

    if ctx.stop.borrow().stopped {
        return LineOutcome {
            target,
            unsettled: VecDeque::new(),
        };
    }

    if restored_waiting {
        match scan_waiting_for_session(&ctx, &target).await {
            Ok(fresh) => line = fresh,
            Err(error) => {
                report_error(&ctx, error.into());
                return LineOutcome {
                    target,
                    unsettled: VecDeque::new(),
                };
            }
        }
    }

    while let Some(row) = line.pop_front() {
        #[cfg(test)]
        await_gate(&ctx.faults, |faults| faults.before_claim.take()).await;

        if ctx.stop.borrow().stopped {
            break;
        }

        let claim = WakeHandoff::Writing {
            attempt: NoticeAttemptId::mint(ctx.clock.utc_now()),
        };
        match apply_claim(&ctx, &row.message_id, &row.target, row.handoff, claim).await {
            Ok(HandoffCommit::Committed) => {}
            Ok(HandoffCommit::ChangedSinceRead) => continue,
            Err(error) => {
                report_error(&ctx, error.into());
                let reopen = WakeSettlement {
                    target: row.target,
                    expected: claim,
                    next: WakeHandoff::Waiting,
                };
                if ctx.stop.borrow().stopped {
                    retry_settle_before_stop(&ctx, &row.message_id, &reopen, 0).await;
                    break;
                }
                return LineOutcome {
                    target,
                    unsettled: VecDeque::from([(row.message_id, reopen)]),
                };
            }
        }

        #[cfg(test)]
        await_gate(&ctx.faults, |faults| faults.after_claim.take()).await;

        let reopen = WakeSettlement {
            target: row.target.clone(),
            expected: claim,
            next: WakeHandoff::Waiting,
        };
        if ctx.stop.borrow().stopped {
            retry_settle_before_stop(&ctx, &row.message_id, &reopen, 0).await;
            break;
        }

        let request = WakeDeliveryRequest {
            message_id: row.message_id.clone(),
            wake_id: row.wake_id,
            target: row.target.clone(),
            text: row.text,
            delivery: row.delivery,
            generation_guard: row.generation_guard,
        };
        let outcome = tokio::select! {
            biased;
            () = wait_for_stop(&mut ctx.stop) => break,
            outcome = ctx.port.deliver_wake(request) => outcome,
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
            Err(WakeHandoverUncertain) => WakeHandoff::NotKnown {
                receipt: HandoffReceiptState::Owed,
            },
        };
        let settlement = WakeSettlement {
            target: row.target,
            expected: claim,
            next,
        };

        #[cfg(test)]
        await_gate(&ctx.faults, |faults| faults.before_save.take()).await;

        match apply_save(&ctx, &row.message_id, &settlement).await {
            Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => {
                #[cfg(test)]
                await_gate(&ctx.faults, |faults| faults.after_save.take()).await;
                if ctx.stop.borrow().stopped {
                    break;
                }
            }
            Err(error) => {
                report_error(&ctx, error.into());
                if ctx.stop.borrow().stopped {
                    retry_settle_before_stop(&ctx, &row.message_id, &settlement, 1).await;
                    break;
                }
                #[cfg(test)]
                await_gate(&ctx.faults, |faults| faults.after_save.take()).await;
                return LineOutcome {
                    target,
                    unsettled: VecDeque::from([(row.message_id, settlement)]),
                };
            }
        }
    }

    LineOutcome {
        target,
        unsettled: VecDeque::new(),
    }
}

pub(super) async fn settle_before_stop_with_report(
    inbox: &SharedRecipientInbox,
    clock: &Arc<dyn RuntimeClock>,
    #[cfg(test)] faults: &Arc<std::sync::Mutex<TestFaults>>,
    id: &MessageId,
    settlement: &WakeSettlement,
    report: &mut (dyn FnMut(InboxCustodyError) + Send),
) {
    for retry in 0..=REOPEN_RETRY_LIMIT {
        match apply_save_raw(
            inbox,
            clock,
            #[cfg(test)]
            faults,
            id,
            settlement,
        )
        .await
        {
            Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => return,
            Err(error) => report(error.into()),
        }
        if retry < REOPEN_RETRY_LIMIT {
            clock.sleep_for(REOPEN_RETRY_BACKOFF).await;
        }
    }
}

async fn retry_settle_before_stop(
    ctx: &LineContext,
    id: &MessageId,
    settlement: &WakeSettlement,
    start_retry: usize,
) {
    for retry in start_retry..=REOPEN_RETRY_LIMIT {
        if retry > 0 {
            ctx.clock.sleep_for(REOPEN_RETRY_BACKOFF).await;
        }
        match apply_save(ctx, id, settlement).await {
            Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => return,
            Err(error) => report_error(ctx, error.into()),
        }
    }
}

async fn scan_waiting_for_session(
    ctx: &LineContext,
    target: &SessionRef,
) -> Result<VecDeque<WakeHandoffRow>, InboxStoreError> {
    let mut inbox = ctx.inbox.lock().await;
    let scan = inbox.store.scan_unfinished_wake_handoffs().await?;
    let rows = inbox_scan(scan, &mut inbox.operator_events);
    Ok(rows
        .into_iter()
        .filter(|row| &row.target == target && row.handoff == WakeHandoff::Waiting)
        .collect())
}

async fn apply_claim(
    ctx: &LineContext,
    id: &MessageId,
    expected_target: &SessionRef,
    expected: WakeHandoff,
    next: WakeHandoff,
) -> Result<HandoffCommit, InboxStoreError> {
    #[cfg(test)]
    let injected = ctx
        .faults
        .lock()
        .ok()
        .and_then(|mut guard| guard.claim_faults.pop_front());
    #[cfg(test)]
    if let Some(ClaimFault::BeforeWrite(error)) = injected {
        if let Ok(mut guard) = ctx.faults.lock() {
            guard.claim_fail_before_hits += 1;
        }
        return Err(error);
    }
    let result = compare(&ctx.inbox, &ctx.clock, id, expected_target, expected, next).await;
    #[cfg(test)]
    if let Some(ClaimFault::AfterWrite(error)) = injected {
        let _ = result?;
        if let Ok(mut guard) = ctx.faults.lock() {
            guard.claim_fail_after_hits += 1;
        }
        return Err(error);
    }
    result
}

async fn apply_save(
    ctx: &LineContext,
    id: &MessageId,
    settlement: &WakeSettlement,
) -> Result<HandoffCommit, InboxStoreError> {
    apply_save_raw(
        &ctx.inbox,
        &ctx.clock,
        #[cfg(test)]
        &ctx.faults,
        id,
        settlement,
    )
    .await
}

async fn apply_save_raw(
    inbox: &SharedRecipientInbox,
    clock: &Arc<dyn RuntimeClock>,
    #[cfg(test)] faults: &Arc<std::sync::Mutex<TestFaults>>,
    id: &MessageId,
    settlement: &WakeSettlement,
) -> Result<HandoffCommit, InboxStoreError> {
    #[cfg(test)]
    let injected = faults.lock().ok().and_then(|mut guard| {
        if let Some(front) = guard.save_faults.front() {
            if matches!(front, SaveFault::ReopenOnly(_)) && settlement.next != WakeHandoff::Waiting
            {
                return None;
            }
            return guard.save_faults.pop_front();
        }
        None
    });
    #[cfg(test)]
    match injected {
        Some(SaveFault::BeforeWrite(error) | SaveFault::ReopenOnly(error)) => {
            if let Ok(mut guard) = faults.lock() {
                guard.save_fail_before_hits += 1;
            }
            return Err(error);
        }
        Some(SaveFault::AfterWrite(error)) => {
            let _ = compare(
                inbox,
                clock,
                id,
                &settlement.target,
                settlement.expected,
                settlement.next,
            )
            .await?;
            if let Ok(mut guard) = faults.lock() {
                guard.save_fail_after_hits += 1;
            }
            return Err(error);
        }
        None => {}
    }
    compare(
        inbox,
        clock,
        id,
        &settlement.target,
        settlement.expected,
        settlement.next,
    )
    .await
}

pub(super) async fn compare(
    inbox: &SharedRecipientInbox,
    clock: &Arc<dyn RuntimeClock>,
    id: &MessageId,
    expected_target: &SessionRef,
    expected: WakeHandoff,
    next: WakeHandoff,
) -> Result<HandoffCommit, InboxStoreError> {
    inbox
        .lock()
        .await
        .store
        .compare_and_set_wake_handoff(id, expected_target, expected, next, clock.utc_now())
        .await
}

fn report_error(ctx: &LineContext, error: InboxCustodyError) {
    let _ = ctx.error_tx.send(error);
}

#[cfg(test)]
async fn await_gate(
    faults: &Arc<std::sync::Mutex<TestFaults>>,
    take: impl FnOnce(
        &mut TestFaults,
    ) -> Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
) {
    let gate = faults.lock().ok().and_then(|mut guard| take(&mut guard));
    if let Some((arrived, release)) = gate {
        let _ = arrived.send(());
        let _ = release.await;
    }
}
