#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Delivers schedule run outcomes to Central and classifies settled vs deferred replies.

use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportReply, ScheduleRunReportResult, ScheduleRunTarget,
    },
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use switchboard_machine_core_store::ScheduleOutcomeWrite;

use crate::schedule_attempt_book::ScheduleAttemptStorePort;
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

pub(crate) type ReportKey = (ScheduleRunId, StartAttempt);

pub(crate) struct ReportTaskDone {
    pub(crate) key: ReportKey,
    pub(crate) progressed: bool,
    pub(crate) drained_fallback: usize,
}

pub(crate) async fn acknowledge_outcome(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    count: usize,
) -> bool {
    if store
        .mark_acknowledged(run_id, attempt, count, clock.utc_now())
        .await
        .is_ok()
    {
        true
    } else {
        tracing::warn!("could not mark schedule outcome acknowledged");
        false
    }
}

pub(crate) async fn deliver_for_key(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    key: ReportKey,
    fallback: Vec<ScheduleRunOutcome>,
    explicit_replay: Vec<ScheduleRunOutcome>,
) -> ReportTaskDone {
    // Retry persisting queued fallback outcomes first so they become durable the moment
    // SQLite recovers, even while the Central link is still unavailable.
    let mut persisted_fallback = 0;
    for outcome in &fallback {
        match store.record(&key.0, key.1, outcome, clock.utc_now()).await {
            Ok(
                ScheduleOutcomeWrite::Recorded { .. }
                | ScheduleOutcomeWrite::Duplicate
                | ScheduleOutcomeWrite::StaleAttempt,
            ) => persisted_fallback += 1,
            Err(_) => break,
        }
    }
    let remaining_fallback: Vec<_> = fallback.into_iter().skip(persisted_fallback).collect();

    let mut progressed = false;
    let can_deliver_fallback = match store.pending_for(&key.0, key.1).await {
        Ok(Some(pending)) => {
            let (sent_all, acked) = deliver_pending_list(
                reporter,
                store,
                clock,
                &pending.run_id,
                pending.attempt,
                pending.acknowledged_count,
                pending.outcomes,
            )
            .await;
            progressed |= acked;
            // Never deliver fallback completion until every earlier persisted outcome settled.
            sent_all
        }
        Ok(None) => {
            if !explicit_replay.is_empty() {
                for outcome in explicit_replay {
                    if !reporter.deliver(outcome).await {
                        return ReportTaskDone {
                            key,
                            progressed,
                            drained_fallback: persisted_fallback,
                        };
                    }
                }
            }
            true
        }
        Err(_) => matches!(
            remaining_fallback.first(),
            Some(ScheduleRunOutcome::TurnAccepted { .. } | ScheduleRunOutcome::StartFailed { .. })
        ),
    };
    let mut settled_fallback = 0;
    if can_deliver_fallback {
        for outcome in remaining_fallback {
            if !reporter.deliver(outcome).await {
                break;
            }
            settled_fallback += 1;
        }
    }
    ReportTaskDone {
        key,
        progressed: progressed || settled_fallback > 0,
        drained_fallback: persisted_fallback + settled_fallback,
    }
}

pub(crate) async fn deliver_pending_list(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    acknowledged_count: usize,
    outcomes: Vec<ScheduleRunOutcome>,
) -> (bool, bool) {
    let mut progressed = false;
    for (offset, outcome) in outcomes.into_iter().enumerate() {
        if !reporter.deliver(outcome).await {
            return (false, progressed);
        }
        let count = acknowledged_count + offset + 1;
        progressed |= acknowledge_outcome(store, clock, run_id, attempt, count).await;
    }
    (true, progressed)
}

const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) trait OutboundDelivery: Send + Sync {
    /// Returns `true` ONLY when Central definitively disposed of the report.
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool>;
}

pub(crate) struct Reporter {
    pub(crate) central: CentralWorkPort,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) target: ScheduleRunTarget,
    pub(crate) run_id: ScheduleRunId,
    pub(crate) attempt: StartAttempt,
}

impl OutboundDelivery for Reporter {
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let report = ReportScheduleRunOutcome {
                run_id: self.run_id.clone(),
                attempt: self.attempt,
                outcome,
            };
            for retry in 0..=REPORT_RETRIES {
                let deadline = self.clock.monotonic_now().after(REPORT_BUDGET);
                let response = self
                    .central
                    .call::<ReportScheduleRunOutcomeRpc>(
                        self.target.organization_id.clone(),
                        report.clone(),
                        deadline,
                    )
                    .await;
                match classify_report(response) {
                    ReportDisposition::Settled => return true,
                    ReportDisposition::Defer => return false,
                    ReportDisposition::RetryNow if retry == REPORT_RETRIES => return false,
                    ReportDisposition::RetryNow => {}
                }
                self.clock
                    .sleep_until(self.clock.monotonic_now().after(REPORT_BACKOFF))
                    .await;
            }
            false
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReportDisposition {
    /// Central definitively answered or permanently rejected this report; mark acknowledged.
    Settled,
    /// Transient transport/server fault on the current link; retry shortly.
    RetryNow,
    /// Interrupted or lapsed link; stop retrying now WITHOUT advancing acknowledged_count.
    Defer,
}

pub(crate) fn classify_report(
    response: CentralWorkOutcome<ScheduleRunReportReply>,
) -> ReportDisposition {
    match response {
        CentralWorkOutcome::Answered(reply) => match reply.result {
            ScheduleRunReportResult::Recorded {}
            | ScheduleRunReportResult::AlreadyRecorded {}
            | ScheduleRunReportResult::StaleAttempt {}
            | ScheduleRunReportResult::UnknownRun {} => ReportDisposition::Settled,
        },
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::WrongTarget
            | LinkCallRefusal::UnknownCall
            | LinkCallRefusal::NotPermitted,
        )
        | CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame) => {
            ReportDisposition::Settled
        }
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::CentralFault)
        | CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => ReportDisposition::RetryNow,
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::AuthorityLapsed { .. } | LinkCallRefusal::SessionProofNotAccepted,
        ) => ReportDisposition::Defer,
        CentralWorkOutcome::RefusedByLink(refusal) => match refusal.valid_move() {
            crate::CentralWorkNextMove::Wait => ReportDisposition::RetryNow,
            crate::CentralWorkNextMove::EnrollThisMac
            | crate::CentralWorkNextMove::EnrollThisMacAgain
            | crate::CentralWorkNextMove::NoneForThisRun => ReportDisposition::Defer,
        },
        CentralWorkOutcome::NotReached(CallNotReached::Ended(ending))
        | CentralWorkOutcome::AnswerLost(ending) => match ending {
            CallEnding::Deadline
            | CallEnding::WriterWindowElapsed
            | CallEnding::TransportLost
            | CallEnding::CarrierClosed(_)
            | CallEnding::SettingsChanged => ReportDisposition::RetryNow,
            CallEnding::InvalidFrame
            | CallEnding::EnrollmentEnded(_)
            | CallEnding::DeliveryConsumerStalled
            | CallEnding::Shutdown
            | CallEnding::DriverDropped
            | CallEnding::CallerCancelled => ReportDisposition::Defer,
        },
    }
}
