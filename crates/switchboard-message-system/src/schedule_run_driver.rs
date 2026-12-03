#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Admits bounded schedule attempts and reports their ordered outcomes.

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ScheduleRunOutcome, ScheduleRunTarget, StartScheduleRun, StartScheduleRunAdmission,
        StartScheduleRunReceipt, dispatch_start_schedule_run,
    },
};
use futures_util::future::BoxFuture;
use router_clock::{ClockInstant, RuntimeClock};
use std::{collections::HashSet, sync::Arc, time::Duration};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt, Timestamp};
use switchboard_machine_core_store::{
    PendingScheduleCursor, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

use crate::CentralWorkPort;
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::schedule_run_reporter::{OutboundDelivery, Reporter};

use crate::schedule_attempt_book::{
    MAX_RUNNING_ATTEMPTS, ScheduleAttemptStorePort, StartAdmission,
};

const MAX_REPORT_TASKS: usize = 4 * MAX_RUNNING_ATTEMPTS;
const PERSIST_RETRIES: usize = 4;
const PERSIST_BACKOFF: Duration = Duration::from_secs(1);
const REPORT_RESUME_BACKOFF: Duration = Duration::from_secs(5);

type ReportKey = (ScheduleRunId, StartAttempt);

pub(crate) async fn run_schedule_calls(
    calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    stop: watch::Receiver<bool>,
) {
    let report_clock = clock.clone();
    let report_target = this_mac.clone();
    let make_reporter =
        move |run_id: ScheduleRunId, attempt: StartAttempt| -> Arc<dyn OutboundDelivery> {
            Arc::new(Reporter {
                central: central.clone(),
                clock: report_clock.clone(),
                target: report_target.clone(),
                run_id,
                attempt,
            })
        };
    run_schedule_calls_with_reporter(
        calls,
        this_mac,
        executor,
        clock,
        attempt_store,
        stop,
        make_reporter,
    )
    .await;
}

struct ReceivedCall {
    request: Box<MacCall>,
    reply: Box<dyn FnOnce(Result<MacCallReply, LinkCallRefusal>) + Send>,
}

trait MacCallSource {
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

async fn run_schedule_calls_with_reporter(
    mut calls: impl MacCallSource,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    mut stop: watch::Receiver<bool>,
    make_reporter: impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
) {
    let mut driver = AttemptDriver::new(executor, clock, attempt_store);
    let mut next_prune = driver.clock.monotonic_now();
    let mut next_resume = driver.clock.monotonic_now();
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
            Some(_) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {}
            Some(_) = driver.persist_tasks.join_next(), if !driver.persist_tasks.is_empty() => {}
            Some(joined) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                if let Ok((key, progressed)) = joined {
                    driver.finish_report_task(&key);
                    // Only drain immediately after definitive progress; deferred/failing tasks
                    // wait for the paced resume timer instead of tight-looping a parked link.
                    if progressed {
                        driver.resume_unacknowledged(&make_reporter).await;
                    }
                }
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
                let Some(ReceivedCall { request, reply }) = incoming else { return };
                let (start, mut receipt) = match validate_start(&this_mac, *request).await {
                    Ok(start) => start,
                    Err(reason) => {
                        reply(Err(reason));
                        continue;
                    }
                };
                let admission = match driver.admit(&start).await {
                    Ok(admission) => admission,
                    Err(_) => {
                        reply(Err(LinkCallRefusal::CentralFault));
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
                reply(Ok(receipt));
                driver.dispatch(start, admission, reporter);
            }
        }
    }
}

struct AttemptDriver {
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    // Independently polled Tokio tasks prevent SQLite mutex self-deadlock and decouple
    // persistence lifetime from outbound delivery ownership.
    jobs: JoinSet<()>,
    persist_tasks: JoinSet<()>,
    report_tasks: JoinSet<(ReportKey, bool)>,
    active_reports: HashSet<ReportKey>,
    resume_cursor: Option<PendingScheduleCursor>,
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
            jobs: JoinSet::new(),
            persist_tasks: JoinSet::new(),
            report_tasks: JoinSet::new(),
            active_reports: HashSet::new(),
            resume_cursor: None,
        }
    }

    fn available(&self) -> bool {
        self.jobs.len() < MAX_RUNNING_ATTEMPTS
            && self.persist_tasks.len() < MAX_REPORT_TASKS
            && self.report_tasks.len() < MAX_REPORT_TASKS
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
        let free_slots = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if free_slots == 0 {
            return;
        }
        // Bound the query to free_slots so resume_cursor never advances past unqueued rows.
        let page = match self
            .attempt_store
            .unacknowledged(free_slots, self.resume_cursor.as_ref())
            .await
        {
            Ok(page) => page,
            Err(_) => {
                tracing::warn!("could not read unacknowledged schedule outcomes");
                return;
            }
        };
        // Advance the cursor across pages so failing reports on page 1 never starve later rows.
        self.resume_cursor = page.next_cursor;
        for item in page.items {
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
            self.report_tasks.spawn(async move {
                let progressed = deliver_pending_list(
                    reporter.as_ref(),
                    store.as_ref(),
                    clock.as_ref(),
                    &item.run_id,
                    item.attempt,
                    item.acknowledged_count,
                    item.outcomes,
                )
                .await;
                (key, progressed)
            });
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
                self.jobs.spawn(async move {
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
                });
                let persist_store = self.attempt_store.clone();
                let persist_start = start.clone();
                let persist_clock = self.clock.clone();
                let fallback_reporter = reporter.clone();
                self.persist_tasks.spawn(async move {
                    persist_outcomes(
                        persist_store.as_ref(),
                        persist_clock.as_ref(),
                        fallback_reporter.as_ref(),
                        &persist_start,
                        observed,
                        outgoing,
                    )
                    .await;
                });
                let clock = self.clock.clone();
                self.active_reports.insert(key.clone());
                // Delivery owns active_reports independently of observation/persistence, so a
                // failed report releases the key for resume/replay while the turn still runs.
                self.report_tasks.spawn(async move {
                    let progressed = deliver_outcomes(
                        reporter.as_ref(),
                        store.as_ref(),
                        clock.as_ref(),
                        &start.run_id,
                        start.attempt,
                        delivery,
                    )
                    .await;
                    (key, progressed)
                });
            }
            StartAdmission::Replay(outcomes)
                if !outcomes.is_empty()
                    && self.report_tasks.len() < MAX_REPORT_TASKS
                    && self.active_reports.insert(key.clone()) =>
            {
                let store = self.attempt_store.clone();
                let clock = self.clock.clone();
                self.report_tasks.spawn(async move {
                    let progressed = deliver_pending_list(
                        reporter.as_ref(),
                        store.as_ref(),
                        clock.as_ref(),
                        &start.run_id,
                        start.attempt,
                        0,
                        outcomes,
                    )
                    .await;
                    (key, progressed)
                });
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
    clock: &dyn RuntimeClock,
    fallback_reporter: &dyn OutboundDelivery,
    start: &StartScheduleRun,
    mut observed: mpsc::Receiver<ObservedOutcome>,
    outgoing: mpsc::Sender<(Option<usize>, ScheduleRunOutcome)>,
) {
    while let Some(report) = observed.recv().await {
        let mut recorded = None;
        for retry in 0..=PERSIST_RETRIES {
            match store.record(start, &report.outcome, report.utc).await {
                Ok(write) => {
                    recorded = Some(write);
                    break;
                }
                Err(_) if retry < PERSIST_RETRIES => {
                    clock
                        .sleep_until(clock.monotonic_now().after(PERSIST_BACKOFF))
                        .await;
                }
                Err(_) => tracing::warn!("could not persist schedule outcome after retries"),
            }
        }
        match recorded {
            Some(ScheduleOutcomeWrite::Recorded { count }) => {
                // If outgoing already closed after an outage, the row is persisted for resume.
                let _ = outgoing.send((Some(count), report.outcome)).await;
            }
            Some(ScheduleOutcomeWrite::Duplicate | ScheduleOutcomeWrite::StaleAttempt) => {}
            None => {
                // If persistence failed AND the original delivery task already exited, deliver
                // directly over the live Central link instead of dropping the outcome.
                if let Err(unsent) = outgoing.send((None, report.outcome)).await {
                    let _ = fallback_reporter.deliver(unsent.0.1).await;
                }
            }
        }
    }
}

async fn acknowledge_outcome(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    count: Option<usize>,
) -> bool {
    let Some(count) = count else {
        return false;
    };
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

async fn deliver_outcomes(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    mut outcomes: mpsc::Receiver<(Option<usize>, ScheduleRunOutcome)>,
) -> bool {
    let mut progressed = false;
    while let Some((count, outcome)) = outcomes.recv().await {
        if !reporter.deliver(outcome).await {
            return progressed;
        }
        progressed |= acknowledge_outcome(store, clock, run_id, attempt, count).await;
    }
    progressed
}

async fn deliver_pending_list(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    acknowledged_count: usize,
    outcomes: Vec<ScheduleRunOutcome>,
) -> bool {
    let mut progressed = false;
    for (offset, outcome) in outcomes.into_iter().enumerate() {
        if !reporter.deliver(outcome).await {
            return progressed;
        }
        let count = Some(acknowledged_count + offset + 1);
        progressed |= acknowledge_outcome(store, clock, run_id, attempt, count).await;
    }
    progressed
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

#[cfg(test)]
#[path = "schedule_run_driver_test.rs"]
mod tests;
