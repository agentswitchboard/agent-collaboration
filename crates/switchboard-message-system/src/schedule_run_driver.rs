#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Admits bounded schedule attempts and reports their ordered outcomes.

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportResult, ScheduleRunTarget, StartScheduleRun, StartScheduleRunReceipt,
        dispatch_start_schedule_run,
    },
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use tokio::sync::watch;

use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

use crate::schedule_attempt_book::{AttemptBook, MAX_RUNNING_ATTEMPTS, StartAdmission};

const MAX_REPLAYS: usize = MAX_RUNNING_ATTEMPTS;
const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) async fn run_schedule_calls(
    calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    mut stop: watch::Receiver<bool>,
) {
    let attempts = Arc::new(Mutex::new(AttemptBook::default()));
    let mut jobs = FuturesUnordered::<ScheduleRunFuture<'static>>::new();
    let mut replays = FuturesUnordered::<ScheduleRunFuture<'static>>::new();
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
            Some(()) = jobs.next(), if !jobs.is_empty() => {}
            Some(()) = replays.next(), if !replays.is_empty() => {}
            incoming = calls.next_call() => {
                let Some(incoming) = incoming else { return };
                let (start, receipt) = match validate_start(&this_mac, *incoming.request).await {
                    Ok(start) => start,
                    Err(reason) => {
                        let _ = incoming.answer.refuse(reason);
                        continue;
                    }
                };
                let admission = lock(&attempts).admit(&start, clock.monotonic_now());
                if matches!(admission, StartAdmission::Full) {
                    let _ = incoming.answer.refuse(LinkCallRefusal::NotPermitted);
                    continue;
                }
                let reporter = Reporter {
                    central: central.clone(), clock: clock.clone(), target: this_mac.clone(),
                    run_id: start.run_id.clone(), attempt: start.attempt,
                };
                let acknowledged = incoming.answer.answer(receipt).is_ok();
                match admission {
                    StartAdmission::Execute if acknowledged => {
                        lock(&attempts).begin(&start, clock.monotonic_now());
                        let (executor, clock, attempts) = (executor.clone(), clock.clone(), attempts.clone());
                        jobs.push(Box::pin(async move {
                            execute_attempt(executor.as_ref(), start, &reporter, clock.as_ref(), &attempts).await;
                        }));
                    }
                    StartAdmission::Replay(outcomes) if !outcomes.is_empty() && replays.len() < MAX_REPLAYS => {
                        replays.push(Box::pin(async move {
                            for outcome in outcomes {
                                reporter.report(outcome).await;
                            }
                        }));
                    }
                    StartAdmission::Replay(_) | StartAdmission::Full | StartAdmission::Execute => {}
                }
            }
        }
    }
}

fn lock(book: &Mutex<AttemptBook>) -> MutexGuard<'_, AttemptBook> {
    book.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn execute_attempt(
    executor: &dyn ScheduleRunExecutionPort,
    start: StartScheduleRun,
    outbound: &dyn ScheduleRunReporter,
    clock: &dyn RuntimeClock,
    attempts: &Mutex<AttemptBook>,
) {
    let (accepted, mut deadline) = watch::channel(None::<ClockInstant>);
    let observer = ObservedReporter {
        outbound,
        clock,
        attempts,
        accepted,
        run_id: start.run_id.clone(),
        timeout: Duration::from_secs(u64::from(start.run_timeout_seconds.seconds())),
    };
    // Dropping this future releases only the observation. The Host's provider
    // session owns the dispatched turn and continues without our observer.
    tokio::select! {
        biased;
        () = async {
            let at = deadline.wait_for(Option::is_some).await.ok().and_then(|next| *next);
            if let Some(at) = at { clock.sleep_until(at).await; }
        } => {}
        () = executor.execute(start, &observer) => {}
    }
    lock(attempts).finished(&observer.run_id, clock.monotonic_now());
}

struct ObservedReporter<'run> {
    outbound: &'run dyn ScheduleRunReporter,
    clock: &'run dyn RuntimeClock,
    attempts: &'run Mutex<AttemptBook>,
    accepted: watch::Sender<Option<ClockInstant>>,
    run_id: ScheduleRunId,
    timeout: Duration,
}

impl ScheduleRunReporter for ObservedReporter<'_> {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        let now = self.clock.monotonic_now();
        if !lock(self.attempts).remember(&self.run_id, &outcome, now) {
            return Box::pin(std::future::ready(()));
        }
        if matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. }) {
            self.accepted.send_replace(Some(now.after(self.timeout)));
        }
        self.outbound.report(outcome)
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
