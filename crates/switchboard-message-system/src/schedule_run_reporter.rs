#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Delivers schedule run outcomes to Central and classifies settled vs deferred replies.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportReply, ScheduleRunReportResult, ScheduleRunTarget, StartScheduleRun,
        StartScheduleRunAdmission, StartScheduleRunReceipt, dispatch_start_schedule_run,
    },
};
use futures_util::future::BoxFuture;
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt, Timestamp};
use switchboard_machine_core_store::ScheduleOutcomeWrite;
use tokio::sync::{mpsc, watch};

use crate::schedule_attempt_book::ScheduleAttemptStorePort;
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

const PERSIST_RETRIES: usize = 4;
const PERSIST_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) type ReportKey = (ScheduleRunId, StartAttempt);

pub(crate) struct ObservedOutcome {
    pub(crate) outcome: ScheduleRunOutcome,
    pub(crate) utc: Timestamp,
}

pub(crate) enum PersistNotice {
    Persisted(ReportKey),
    Unpersisted {
        key: ReportKey,
        outcome: ScheduleRunOutcome,
    },
}

pub(crate) struct ReportTaskDone {
    pub(crate) key: ReportKey,
    pub(crate) progressed: bool,
    pub(crate) drained_fallback: Vec<ScheduleRunOutcome>,
}

pub(crate) struct ReceivedCall {
    pub(crate) request: Box<MacCall>,
    pub(crate) reply: Box<dyn FnOnce(Result<MacCallReply, LinkCallRefusal>) + Send>,
}

pub(crate) trait MacCallSource {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>>;
}

impl MacCallSource for MacCallHandle {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>> {
        Box::pin(async move {
            MacCallHandle::next_call(self)
                .await
                .map(|incoming| ReceivedCall {
                    request: incoming.request,
                    reply: Box::new(move |outcome| match outcome {
                        Ok(reply) => {
                            let _ = incoming.answer.answer(reply);
                        }
                        Err(reason) => {
                            let _ = incoming.answer.refuse(reason);
                        }
                    }),
                })
        })
    }
}

pub(crate) async fn validate_start(
    target: &ScheduleRunTarget,
    request: MacCall,
) -> Result<(StartScheduleRun, MacCallReply), LinkCallRefusal> {
    let MacCall::StartScheduleRun(envelope) = request else {
        return Err(LinkCallRefusal::UnknownCall);
    };
    let mut checked = None;
    let receipt = dispatch_start_schedule_run(target, envelope, |start| {
        let receipt = StartScheduleRunReceipt {
            run_id: start.run_id.clone(),
            attempt: start.attempt,
            admission: StartScheduleRunAdmission::Accepted,
        };
        checked = Some(start);
        std::future::ready(receipt)
    })
    .await
    .map_err(|_| LinkCallRefusal::WrongTarget)?;
    let start = checked.ok_or(LinkCallRefusal::CentralFault)?;
    Ok((start, MacCallReply::StartScheduleRun(receipt)))
}

#[expect(
    clippy::too_many_arguments,
    reason = "observer coordinates execution, clock, channels, invocation flag, and timeout"
)]
pub(crate) async fn observe_attempt(
    executor: &dyn ScheduleRunExecutionPort,
    start: StartScheduleRun,
    clock: &dyn RuntimeClock,
    pending: mpsc::Sender<ObservedOutcome>,
    accepted: watch::Sender<Option<ClockInstant>>,
    mut deadline: watch::Receiver<Option<ClockInstant>>,
    timeout: Duration,
    invoked: Arc<AtomicBool>,
) {
    let reporter = ObservedReporter {
        pending,
        clock,
        accepted,
        timeout,
    };
    // Mark invocation immediately before polling the provider so graceful shutdown only settles
    // StartFailed(MacOffline) for claims it can prove never entered provider execution.
    invoked.store(true, Ordering::SeqCst);
    // Dropping the observer releases the slot without cancelling the provider turn.
    tokio::select! {
        biased;
        () = async {
            let at = deadline.wait_for(Option::is_some).await.ok().and_then(|next| *next);
            if let Some(at) = at { clock.sleep_until(at).await; }
        } => {}
        () = executor.execute(start, &reporter) => {}
    }
}

struct ObservedReporter<'run> {
    pending: mpsc::Sender<ObservedOutcome>,
    clock: &'run dyn RuntimeClock,
    accepted: watch::Sender<Option<ClockInstant>>,
    timeout: Duration,
}

impl ScheduleRunReporter for ObservedReporter<'_> {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        Box::pin(async move {
            let now = self.clock.monotonic_now();
            if matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. })
                && self.accepted.borrow().is_none()
            {
                self.accepted.send_replace(Some(now.after(self.timeout)));
            }
            // Enqueue without awaiting SQLite so a slow local write cannot stall turn observation.
            let _ = self
                .pending
                .send(ObservedOutcome {
                    outcome,
                    utc: self.clock.utc_now(),
                })
                .await;
        })
    }
}

pub(crate) async fn persist_outcomes(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    start: &StartScheduleRun,
    mut observed: mpsc::Receiver<ObservedOutcome>,
    notices: mpsc::UnboundedSender<PersistNotice>,
    mut stop: watch::Receiver<bool>,
) {
    let key = (start.run_id.clone(), start.attempt);
    while let Some(report) = observed.recv().await {
        let mut recorded = None;
        for retry in 0..=PERSIST_RETRIES {
            match store
                .record(&start.run_id, start.attempt, &report.outcome, report.utc)
                .await
            {
                Ok(write) => {
                    recorded = Some(write);
                    break;
                }
                Err(_) if retry < PERSIST_RETRIES && !*stop.borrow() => {
                    let next = clock.monotonic_now().after(PERSIST_BACKOFF);
                    tokio::select! {
                        biased;
                        () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                            if let Ok(write) = store
                                .record(&start.run_id, start.attempt, &report.outcome, report.utc)
                                .await
                            {
                                recorded = Some(write);
                            }
                            break;
                        }
                        () = clock.sleep_until(next) => {}
                    }
                }
                Err(_) => {
                    tracing::warn!("could not persist schedule outcome after retries");
                    break;
                }
            }
        }
        match recorded {
            Some(ScheduleOutcomeWrite::Recorded { .. }) => {
                let _ = notices.send(PersistNotice::Persisted(key.clone()));
            }
            Some(ScheduleOutcomeWrite::Duplicate | ScheduleOutcomeWrite::StaleAttempt) => {}
            None => {
                let _ = notices.send(PersistNotice::Unpersisted {
                    key: key.clone(),
                    outcome: report.outcome,
                });
            }
        }
    }
}

pub(crate) async fn flush_fallback_entries(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    entries: Vec<(ReportKey, Vec<ScheduleRunOutcome>)>,
) -> Vec<(ReportKey, Vec<ScheduleRunOutcome>)> {
    let mut flushed = Vec::new();
    for (key, outcomes) in entries {
        let persisted = persist_fallback_outcomes(store, clock, &key, &outcomes).await;
        if !persisted.is_empty() {
            flushed.push((key, persisted));
        }
    }
    flushed
}

pub(crate) async fn persist_fallback_outcomes(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    key: &ReportKey,
    outcomes: &[ScheduleRunOutcome],
) -> Vec<ScheduleRunOutcome> {
    let mut persisted = Vec::new();
    for outcome in outcomes {
        match store.record(&key.0, key.1, outcome, clock.utc_now()).await {
            Ok(
                ScheduleOutcomeWrite::Recorded { .. }
                | ScheduleOutcomeWrite::Duplicate
                | ScheduleOutcomeWrite::StaleAttempt,
            ) => persisted.push(outcome.clone()),
            Err(_) => break,
        }
    }
    persisted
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
    let mut drained_fallback = persist_fallback_outcomes(store, clock, &key, &fallback).await;
    let remaining_fallback: Vec<_> = fallback.into_iter().skip(drained_fallback.len()).collect();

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
                            drained_fallback,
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
    let mut settled_fallback = false;
    if can_deliver_fallback {
        for outcome in remaining_fallback {
            if !reporter.deliver(outcome.clone()).await {
                break;
            }
            drained_fallback.push(outcome);
            settled_fallback = true;
        }
    }
    ReportTaskDone {
        key,
        progressed: progressed || settled_fallback,
        drained_fallback,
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
