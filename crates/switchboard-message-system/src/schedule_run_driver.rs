#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Admits bounded schedule attempts and reports their ordered outcomes.

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportResult, ScheduleRunTarget, StartScheduleRun, StartScheduleRunAdmission,
        StartScheduleRunReceipt, dispatch_start_schedule_run,
    },
};
use futures_util::{StreamExt, future::BoxFuture, stream::FuturesUnordered};
use router_clock::{ClockInstant, RuntimeClock};
use std::{collections::HashSet, sync::Arc, time::Duration};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt, Timestamp};
use switchboard_machine_core_store::{ScheduleAttemptStoreError, ScheduleOutcomeWrite};
use tokio::sync::{mpsc, watch};

use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

use crate::schedule_attempt_book::{
    MAX_RUNNING_ATTEMPTS, ScheduleAttemptStorePort, StartAdmission,
};

const MAX_REPORT_TASKS: usize = 4 * MAX_RUNNING_ATTEMPTS;
const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);
const REPORT_RESUME_BACKOFF: Duration = Duration::from_secs(5);

type ReportKey = (ScheduleRunId, StartAttempt);

pub(crate) async fn run_schedule_calls(
    calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    mut stop: watch::Receiver<bool>,
) {
    let mut driver = AttemptDriver::new(executor, clock, attempt_store);
    let mut next_prune = driver.clock.monotonic_now();
    let mut next_resume = driver.clock.monotonic_now();
    let report_clock = driver.clock.clone();
    let make_reporter =
        |run_id: ScheduleRunId, attempt: StartAttempt| -> Arc<dyn OutboundDelivery> {
            Arc::new(Reporter {
                central: central.clone(),
                clock: report_clock.clone(),
                target: this_mac.clone(),
                run_id,
                attempt,
            })
        };
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
            Some(()) = driver.jobs.next(), if !driver.jobs.is_empty() => {}
            Some(key) = driver.report_tasks.next(), if !driver.report_tasks.is_empty() => {
                driver.finish_report_task(&key);
                driver.resume_unacknowledged(&make_reporter).await;
            }
            () = driver.clock.sleep_until(next_resume) => {
                driver.resume_unacknowledged(&make_reporter).await;
                next_resume = driver.clock.monotonic_now().after(REPORT_RESUME_BACKOFF);
            }
            () = driver.clock.sleep_until(next_prune) => {
                if driver.attempt_store.prune(driver.clock.utc_now()).await.is_err() {
                    tracing::warn!("could not prune retained schedule attempts");
                }
                next_prune = driver.clock.monotonic_now().after(Duration::from_secs(86400));
            }
            incoming = calls.next_call() => {
                let Some(incoming) = incoming else { return };
                let (start, mut receipt) = match validate_start(&this_mac, *incoming.request).await {
                    Ok(start) => start,
                    Err(reason) => {
                        let _ = incoming.answer.refuse(reason);
                        continue;
                    }
                };
                let admission = match driver.admit(&start).await {
                    Ok(admission) => admission,
                    Err(_) => {
                        let _ = incoming.answer.refuse(LinkCallRefusal::CentralFault);
                        continue;
                    }
                };
                if matches!(admission, StartAdmission::Full)
                    && let MacCallReply::StartScheduleRun(envelope) = &mut receipt {
                    envelope.body.admission = StartScheduleRunAdmission::CapacityFull;
                }
                let reporter = make_reporter(start.run_id.clone(), start.attempt);
                // The claim is already persisted for Execute; dispatch even if the receipt
                // frame drops so the claimed attempt is never stranded with empty outcomes.
                let _ = incoming.answer.answer(receipt);
                driver.dispatch(start, admission, reporter);
            }
        }
    }
}

trait OutboundDelivery: Send + Sync {
    /// Returns `true` when Central definitively disposed of the report (no further retries).
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool>;
}

struct AttemptDriver {
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    jobs: FuturesUnordered<ScheduleRunFuture<'static>>,
    report_tasks: FuturesUnordered<BoxFuture<'static, ReportKey>>,
    active_reports: HashSet<ReportKey>,
}

impl AttemptDriver {
    fn new(
        executor: Arc<dyn ScheduleRunExecutionPort>,
        clock: Arc<dyn RuntimeClock>,
        attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    ) -> Self {
        Self {
            executor,
            clock,
            attempt_store,
            jobs: FuturesUnordered::new(),
            report_tasks: FuturesUnordered::new(),
            active_reports: HashSet::new(),
        }
    }

    fn available(&self) -> bool {
        self.jobs.len() < MAX_RUNNING_ATTEMPTS && self.report_tasks.len() < MAX_REPORT_TASKS
    }

    fn finish_report_task(&mut self, key: &ReportKey) {
        self.active_reports.remove(key);
    }

    fn admit<'a>(
        &'a self,
        start: &'a StartScheduleRun,
    ) -> BoxFuture<'a, Result<StartAdmission, ScheduleAttemptStoreError>> {
        self.attempt_store
            .admit(start, self.available(), self.clock.utc_now())
    }

    async fn resume_unacknowledged(
        &mut self,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        if self.report_tasks.len() >= MAX_REPORT_TASKS {
            return;
        }
        let pending = match self.attempt_store.unacknowledged(MAX_REPORT_TASKS).await {
            Ok(pending) => pending,
            Err(_) => {
                tracing::warn!("could not read unacknowledged schedule outcomes");
                return;
            }
        };
        for item in pending {
            if self.report_tasks.len() >= MAX_REPORT_TASKS {
                break;
            }
            let key = (item.run_id.clone(), item.attempt);
            if !self.active_reports.insert(key.clone()) {
                continue;
            }
            let reporter = make_reporter(item.run_id.clone(), item.attempt);
            let store = self.attempt_store.clone();
            let clock = self.clock.clone();
            self.report_tasks.push(Box::pin(async move {
                deliver_pending_list(
                    reporter.as_ref(),
                    store.as_ref(),
                    clock.as_ref(),
                    &item.run_id,
                    item.attempt,
                    item.acknowledged_count,
                    item.outcomes,
                )
                .await;
                key
            }));
        }
    }

    fn dispatch(
        &mut self,
        start: StartScheduleRun,
        admission: StartAdmission,
        reporter: Arc<dyn OutboundDelivery>,
    ) {
        let key = (start.run_id.clone(), start.attempt);
        match admission {
            StartAdmission::Execute => {
                let (pending, observed) = mpsc::channel(4);
                let (outgoing, delivery) = mpsc::channel(4);
                let (accepted, deadline) = watch::channel(None);
                let timeout = Duration::from_secs(u64::from(start.run_timeout_seconds.seconds()));
                let executor = self.executor.clone();
                let store = self.attempt_store.clone();
                let clock = self.clock.clone();
                let execution = start.clone();
                self.jobs.push(Box::pin(async move {
                    observe_attempt(
                        executor.as_ref(),
                        execution,
                        clock.as_ref(),
                        pending,
                        accepted,
                        deadline,
                        timeout,
                    )
                    .await;
                }));
                let clock = self.clock.clone();
                self.active_reports.insert(key.clone());
                // Persistence and transport both outlive the observation. Neither slow SQLite
                // writes nor slow RPC replies can block the observer from reading a buffered end.
                self.report_tasks.push(Box::pin(async move {
                    tokio::join!(
                        persist_outcomes(store.as_ref(), &start, observed, outgoing),
                        deliver_outcomes(
                            reporter.as_ref(),
                            store.as_ref(),
                            clock.as_ref(),
                            &start.run_id,
                            start.attempt,
                            delivery,
                        ),
                    );
                    key
                }));
            }
            StartAdmission::Replay(outcomes)
                if !outcomes.is_empty()
                    && self.report_tasks.len() < MAX_REPORT_TASKS
                    && self.active_reports.insert(key.clone()) =>
            {
                let store = self.attempt_store.clone();
                let clock = self.clock.clone();
                self.report_tasks.push(Box::pin(async move {
                    deliver_pending_list(
                        reporter.as_ref(),
                        store.as_ref(),
                        clock.as_ref(),
                        &start.run_id,
                        start.attempt,
                        0,
                        outcomes,
                    )
                    .await;
                    key
                }));
            }
            StartAdmission::Replay(_) | StartAdmission::Full => {}
        }
    }
}

struct ObservedOutcome {
    outcome: ScheduleRunOutcome,
    utc: Timestamp,
}

async fn observe_attempt(
    executor: &dyn ScheduleRunExecutionPort,
    start: StartScheduleRun,
    clock: &dyn RuntimeClock,
    pending: mpsc::Sender<ObservedOutcome>,
    accepted: watch::Sender<Option<ClockInstant>>,
    mut deadline: watch::Receiver<Option<ClockInstant>>,
    timeout: Duration,
) {
    let reporter = ObservedReporter {
        pending,
        clock,
        accepted,
        timeout,
    };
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

async fn persist_outcomes(
    store: &dyn ScheduleAttemptStorePort,
    start: &StartScheduleRun,
    mut observed: mpsc::Receiver<ObservedOutcome>,
    outgoing: mpsc::Sender<(Option<usize>, ScheduleRunOutcome)>,
) {
    while let Some(report) = observed.recv().await {
        match store.record(start, &report.outcome, report.utc).await {
            Ok(ScheduleOutcomeWrite::Recorded { count }) => {
                let _ = outgoing.send((Some(count), report.outcome)).await;
            }
            Ok(ScheduleOutcomeWrite::Duplicate | ScheduleOutcomeWrite::StaleAttempt) => {}
            Err(_) => {
                tracing::warn!("could not persist schedule outcome");
                let _ = outgoing.send((None, report.outcome)).await;
            }
        }
    }
}

async fn deliver_outcomes(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    mut outcomes: mpsc::Receiver<(Option<usize>, ScheduleRunOutcome)>,
) {
    while let Some((count, outcome)) = outcomes.recv().await {
        if !reporter.deliver(outcome).await {
            // Preserve order: leave this and any later outcomes unacknowledged for resume.
            return;
        }
        if let Some(count) = count
            && store
                .mark_acknowledged(run_id, attempt, count, clock.utc_now())
                .await
                .is_err()
        {
            tracing::warn!("could not mark schedule outcome acknowledged");
        }
    }
}

async fn deliver_pending_list(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    acknowledged_count: usize,
    outcomes: Vec<ScheduleRunOutcome>,
) {
    for (offset, outcome) in outcomes.into_iter().enumerate() {
        if !reporter.deliver(outcome).await {
            return;
        }
        let count = acknowledged_count + offset + 1;
        if store
            .mark_acknowledged(run_id, attempt, count, clock.utc_now())
            .await
            .is_err()
        {
            tracing::warn!("could not mark resumed schedule outcome acknowledged");
        }
    }
}

async fn validate_start(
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

struct Reporter {
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    target: ScheduleRunTarget,
    run_id: ScheduleRunId,
    attempt: StartAttempt,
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
                if !retry_report(response) {
                    return true;
                }
                if retry == REPORT_RETRIES {
                    return false;
                }
                self.clock
                    .sleep_until(self.clock.monotonic_now().after(REPORT_BACKOFF))
                    .await;
            }
            false
        })
    }
}

fn retry_report(
    response: CentralWorkOutcome<central_link_protocol::schedule_rpc::ScheduleRunReportReply>,
) -> bool {
    match response {
        CentralWorkOutcome::Answered(reply) => match reply.result {
            ScheduleRunReportResult::Recorded {}
            | ScheduleRunReportResult::AlreadyRecorded {}
            | ScheduleRunReportResult::StaleAttempt {}
            | ScheduleRunReportResult::UnknownRun {} => false,
        },
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::CentralFault)
        | CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => true,
        CentralWorkOutcome::RefusedByLink(refusal) => {
            matches!(refusal.valid_move(), crate::CentralWorkNextMove::Wait)
        }
        CentralWorkOutcome::NotReached(CallNotReached::Ended(ending))
        | CentralWorkOutcome::AnswerLost(ending) => {
            matches!(
                ending,
                CallEnding::Deadline
                    | CallEnding::WriterWindowElapsed
                    | CallEnding::TransportLost
                    | CallEnding::CarrierClosed(_)
                    | CallEnding::SettingsChanged
            )
        }
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::WrongTarget
            | LinkCallRefusal::UnknownCall
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::AuthorityLapsed { .. }
            | LinkCallRefusal::SessionProofNotAccepted,
        )
        | CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame) => false,
    }
}

#[cfg(test)]
#[path = "schedule_run_driver_test.rs"]
mod tests;
