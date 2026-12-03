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
use futures_util::{StreamExt, stream::FuturesUnordered};
use router_clock::{ClockInstant, RuntimeClock};
use std::{sync::Arc, time::Duration};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt, Timestamp};
use switchboard_machine_core_store::{ScheduleAttemptStoreError, ScheduleOutcomeWrite};
use tokio::sync::{mpsc, oneshot, watch};

use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

use crate::schedule_attempt_book::{
    MAX_RUNNING_ATTEMPTS, ScheduleAttemptStorePort, StartAdmission,
};

const MAX_REPORT_TASKS: usize = 4 * MAX_RUNNING_ATTEMPTS;
const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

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
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
            Some(()) = driver.jobs.next(), if !driver.jobs.is_empty() => {}
            Some(()) = driver.report_tasks.next(), if !driver.report_tasks.is_empty() => {}
            () = driver.clock.sleep_until(next_prune) => {
                if driver.attempt_store.prune(driver.clock.utc_now()).await.is_err() {
                    tracing::warn!("could not prune retained schedule attempts");
                }
                next_prune = driver.clock.monotonic_now().after(Duration::from_secs(86400));
            }
            incoming = calls.next_call(), if driver.report_tasks.len() < MAX_REPORT_TASKS => {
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
                let reporter = Arc::new(Reporter {
                    central: central.clone(), clock: driver.clock.clone(), target: this_mac.clone(),
                    run_id: start.run_id.clone(), attempt: start.attempt,
                });
                // The claim is already persisted for Execute; dispatch even if the receipt
                // frame drops so the claimed attempt is never stranded with empty outcomes.
                let _ = incoming.answer.answer(receipt);
                driver.dispatch(start, admission, reporter);
            }
        }
    }
}

struct AttemptDriver {
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    jobs: FuturesUnordered<ScheduleRunFuture<'static>>,
    report_tasks: FuturesUnordered<ScheduleRunFuture<'static>>,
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
        }
    }

    fn admit<'a>(
        &'a self,
        start: &'a StartScheduleRun,
    ) -> futures_util::future::BoxFuture<'a, Result<StartAdmission, ScheduleAttemptStoreError>>
    {
        self.attempt_store.admit(
            start,
            self.jobs.len() < MAX_RUNNING_ATTEMPTS,
            self.clock.utc_now(),
        )
    }

    fn dispatch(
        &self,
        start: StartScheduleRun,
        admission: StartAdmission,
        reporter: Arc<dyn ScheduleRunReporter>,
    ) {
        match admission {
            StartAdmission::Execute => {
                let (pending, observed) = mpsc::channel(2);
                let (outgoing, delivery) = mpsc::channel(2);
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
                        deadline,
                    )
                    .await;
                }));
                // Persistence and transport both outlive the observation. A slow RPC cannot
                // block a later terminal outcome from being retained.
                self.report_tasks.push(Box::pin(async move {
                    tokio::join!(
                        persist_outcomes(
                            store.as_ref(),
                            &start,
                            observed,
                            outgoing,
                            accepted,
                            timeout
                        ),
                        deliver_outcomes(reporter.as_ref(), delivery),
                    );
                }));
            }
            StartAdmission::Replay(outcomes) if !outcomes.is_empty() => {
                self.report_tasks.push(Box::pin(async move {
                    for outcome in outcomes {
                        reporter.report(outcome).await;
                    }
                }))
            }
            StartAdmission::Replay(_) | StartAdmission::Full => {}
        }
    }
}

struct ObservedOutcome {
    outcome: ScheduleRunOutcome,
    at: ClockInstant,
    utc: Timestamp,
    persisted: oneshot::Sender<()>,
}

async fn observe_attempt(
    executor: &dyn ScheduleRunExecutionPort,
    start: StartScheduleRun,
    clock: &dyn RuntimeClock,
    pending: mpsc::Sender<ObservedOutcome>,
    mut deadline: watch::Receiver<Option<ClockInstant>>,
) {
    let reporter = ObservedReporter { pending, clock };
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
}

impl ScheduleRunReporter for ObservedReporter<'_> {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        Box::pin(async move {
            let (persisted, ack) = oneshot::channel();
            if self
                .pending
                .send(ObservedOutcome {
                    outcome,
                    at: self.clock.monotonic_now(),
                    utc: self.clock.utc_now(),
                    persisted,
                })
                .await
                .is_ok()
            {
                let _ = ack.await;
            }
        })
    }
}

async fn persist_outcomes(
    store: &dyn ScheduleAttemptStorePort,
    start: &StartScheduleRun,
    mut observed: mpsc::Receiver<ObservedOutcome>,
    outgoing: mpsc::Sender<ScheduleRunOutcome>,
    accepted: watch::Sender<Option<ClockInstant>>,
    timeout: Duration,
) {
    while let Some(report) = observed.recv().await {
        let stored = store.record(start, &report.outcome, report.utc).await;
        if matches!(report.outcome, ScheduleRunOutcome::TurnAccepted { .. })
            && accepted.borrow().is_none()
        {
            // Acceptance still bounds local observation when storage is unavailable.
            accepted.send_replace(Some(report.at.after(timeout)));
        }
        match stored {
            Ok(ScheduleOutcomeWrite::Recorded) => {
                let _ = outgoing.send(report.outcome).await;
            }
            Ok(ScheduleOutcomeWrite::Duplicate | ScheduleOutcomeWrite::StaleAttempt) => {}
            Err(_) => {
                tracing::warn!("could not persist schedule outcome");
                let _ = outgoing.send(report.outcome).await;
            }
        }
        let _ = report.persisted.send(());
    }
}

async fn deliver_outcomes(
    reporter: &dyn ScheduleRunReporter,
    mut outcomes: mpsc::Receiver<ScheduleRunOutcome>,
) {
    while let Some(outcome) = outcomes.recv().await {
        reporter.report(outcome).await;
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

impl ScheduleRunReporter for Reporter {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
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
                if !retry_report(response) || retry == REPORT_RETRIES {
                    return;
                }
                self.clock
                    .sleep_until(self.clock.monotonic_now().after(REPORT_BACKOFF))
                    .await;
            }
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
