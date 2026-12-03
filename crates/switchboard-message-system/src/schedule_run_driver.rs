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
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::Duration,
};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use switchboard_machine_core_store::{PendingScheduleCursor, ScheduleAttemptStoreError};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

use crate::CentralWorkPort;
use crate::schedule_attempt_book::{
    MAX_RUNNING_ATTEMPTS, ScheduleAttemptStorePort, StartAdmission,
};
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::schedule_run_reporter::{
    ObservedOutcome, OutboundDelivery, PersistNotice, ReportKey, ReportTaskDone, Reporter,
    deliver_for_key, flush_fallback_entries, persist_outcomes,
};

const MAX_REPORT_TASKS: usize = 4 * MAX_RUNNING_ATTEMPTS;
const REPORT_RESUME_BACKOFF: Duration = Duration::from_secs(5);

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
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                driver.drain_and_flush_on_stop().await;
                return;
            }
            Some(_) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {}
            Some(_) = driver.persist_tasks.join_next(), if !driver.persist_tasks.is_empty() => {}
            Some(notice) = driver.persist_events_rx.recv() => {
                driver.handle_persist_notice(notice, &make_reporter);
            }
            Some(joined) = driver.fallback_flush_tasks.join_next(), if !driver.fallback_flush_tasks.is_empty() => {
                if let Ok(flushed) = joined {
                    driver.finish_fallback_flush(flushed);
                }
            }
            Some(joined) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                if let Ok(done) = joined {
                    let progressed = driver.finish_report_task(done, &make_reporter);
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
                let Some(ReceivedCall { request, reply }) = incoming else {
                    driver.drain_and_flush_on_stop().await;
                    return;
                };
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
                // The claim is already persisted for Execute; dispatch even if the receipt
                // frame drops so the claimed attempt is never stranded with empty outcomes.
                reply(Ok(receipt));
                driver.dispatch(start, admission, &make_reporter);
            }
        }
    }
}

struct AttemptDriver {
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    // Independently polled Tokio tasks prevent SQLite mutex self-deadlock and keep
    // at most one ordered delivery task active per (run_id, attempt).
    jobs: JoinSet<()>,
    persist_tasks: JoinSet<()>,
    persist_stop: watch::Sender<bool>,
    fallback_flush_tasks: JoinSet<Vec<(ReportKey, Vec<ScheduleRunOutcome>)>>,
    report_tasks: JoinSet<ReportTaskDone>,
    active_reports: HashSet<ReportKey>,
    pending_followup: HashSet<ReportKey>,
    fallback_outcomes: BTreeMap<ReportKey, Vec<ScheduleRunOutcome>>,
    fallback_cursor: Option<ReportKey>,
    prefer_fallback_first: bool,
    persist_events_tx: mpsc::UnboundedSender<PersistNotice>,
    persist_events_rx: mpsc::UnboundedReceiver<PersistNotice>,
    resume_cursor: Option<PendingScheduleCursor>,
}

impl AttemptDriver {
    fn new(
        executor: Arc<dyn ScheduleRunExecutionPort>,
        clock: Arc<dyn RuntimeClock>,
        attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    ) -> Self {
        let (persist_events_tx, persist_events_rx) = mpsc::unbounded_channel();
        let (persist_stop, _) = watch::channel(false);
        Self {
            executor,
            clock,
            attempt_store,
            jobs: JoinSet::new(),
            persist_tasks: JoinSet::new(),
            persist_stop,
            fallback_flush_tasks: JoinSet::new(),
            report_tasks: JoinSet::new(),
            active_reports: HashSet::new(),
            pending_followup: HashSet::new(),
            fallback_outcomes: BTreeMap::new(),
            fallback_cursor: None,
            prefer_fallback_first: false,
            persist_events_tx,
            persist_events_rx,
            resume_cursor: None,
        }
    }

    fn available(&self) -> bool {
        self.jobs.len() < MAX_RUNNING_ATTEMPTS
            && self.persist_tasks.len() < MAX_REPORT_TASKS
            && self.report_tasks.len() < MAX_REPORT_TASKS
            && self.fallback_outcomes.len() < MAX_REPORT_TASKS
    }

    fn handle_persist_notice(
        &mut self,
        notice: PersistNotice,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let key = match notice {
            PersistNotice::Persisted(key) => key,
            PersistNotice::Unpersisted { key, outcome } => {
                let queue = self.fallback_outcomes.entry(key.clone()).or_default();
                if !queue.contains(&outcome) {
                    queue.push(outcome);
                }
                key
            }
        };
        self.schedule_delivery_for(key, make_reporter, Vec::new());
    }

    fn finish_report_task(
        &mut self,
        done: ReportTaskDone,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) -> bool {
        self.active_reports.remove(&done.key);
        if !done.drained_fallback.is_empty()
            && let Some(queue) = self.fallback_outcomes.get_mut(&done.key)
        {
            queue.retain(|outcome| !done.drained_fallback.contains(outcome));
            if queue.is_empty() {
                self.fallback_outcomes.remove(&done.key);
            }
        }
        let had_followup = self.pending_followup.remove(&done.key);
        if done.progressed && (had_followup || self.fallback_outcomes.contains_key(&done.key)) {
            self.schedule_delivery_for(done.key, make_reporter, Vec::new());
        }
        done.progressed
    }

    fn spawn_fallback_flush(&mut self) {
        if !self.fallback_flush_tasks.is_empty() || self.fallback_outcomes.is_empty() {
            return;
        }
        let entries: Vec<(ReportKey, Vec<ScheduleRunOutcome>)> = self
            .fallback_outcomes
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let store = self.attempt_store.clone();
        let clock = self.clock.clone();
        self.fallback_flush_tasks.spawn(async move {
            flush_fallback_entries(store.as_ref(), clock.as_ref(), entries).await
        });
    }

    fn finish_fallback_flush(&mut self, flushed: Vec<(ReportKey, Vec<ScheduleRunOutcome>)>) {
        for (key, persisted) in flushed {
            if let Some(queue) = self.fallback_outcomes.get_mut(&key) {
                queue.retain(|outcome| !persisted.contains(outcome));
                if queue.is_empty() {
                    self.fallback_outcomes.remove(&key);
                }
            }
            if self.active_reports.contains(&key) {
                self.pending_followup.insert(key);
            }
        }
    }

    async fn drain_and_flush_on_stop(&mut self) {
        // Quiesce observers so their channels close, wake persist workers from retry backoff,
        // and wait for every already-observed outcome before the final SQLite flush.
        self.jobs.abort_all();
        while self.jobs.join_next().await.is_some() {}
        self.fallback_flush_tasks.abort_all();
        while self.fallback_flush_tasks.join_next().await.is_some() {}
        self.persist_stop.send_replace(true);
        while self.persist_tasks.join_next().await.is_some() {}
        while let Ok(notice) = self.persist_events_rx.try_recv() {
            if let PersistNotice::Unpersisted { key, outcome } = notice {
                let queue = self.fallback_outcomes.entry(key).or_default();
                if !queue.contains(&outcome) {
                    queue.push(outcome);
                }
            }
        }
        let entries: Vec<(ReportKey, Vec<ScheduleRunOutcome>)> = self
            .fallback_outcomes
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let flushed =
            flush_fallback_entries(self.attempt_store.as_ref(), self.clock.as_ref(), entries).await;
        self.finish_fallback_flush(flushed);
    }

    fn admit<'a>(
        &'a self,
        start: &'a StartScheduleRun,
    ) -> BoxFuture<'a, Result<StartAdmission, ScheduleAttemptStoreError>> {
        self.attempt_store
            .admit(start, self.available(), self.clock.utc_now())
    }

    fn schedule_delivery_for(
        &mut self,
        key: ReportKey,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
        explicit_replay: Vec<ScheduleRunOutcome>,
    ) {
        if self.active_reports.contains(&key) {
            self.pending_followup.insert(key);
            return;
        }
        if self.report_tasks.len() >= MAX_REPORT_TASKS {
            return;
        }
        self.active_reports.insert(key.clone());
        let fallback = self
            .fallback_outcomes
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let reporter = make_reporter(key.0.clone(), key.1);
        let store = self.attempt_store.clone();
        let clock = self.clock.clone();
        self.report_tasks.spawn(async move {
            deliver_for_key(
                reporter.as_ref(),
                store.as_ref(),
                clock.as_ref(),
                key,
                fallback,
                explicit_replay,
            )
            .await
        });
    }

    async fn resume_unacknowledged(
        &mut self,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        // Persist queued fallback outcomes in a background task independent of wire ownership
        // and start intake so contended SQLite writes can never stall StartScheduleRun replies.
        self.spawn_fallback_flush();
        let total_free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if total_free == 0 {
            return;
        }
        // Share capacity fairly between volatile fallback entries and durable persisted reports
        // so blocked fallback entries can never starve healthy persisted rows.
        self.prefer_fallback_first = !self.prefer_fallback_first;
        let fallback_cap = if self.fallback_outcomes.is_empty() {
            0
        } else if total_free == 1 {
            usize::from(self.prefer_fallback_first)
        } else {
            total_free / 2
        };
        if fallback_cap > 0 {
            self.schedule_fallback_slice(fallback_cap, make_reporter);
        }
        let persisted_slots = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if persisted_slots > 0 {
            // Bound the query to persisted_slots so resume_cursor never skips unqueued rows.
            match self
                .attempt_store
                .unacknowledged(persisted_slots, self.resume_cursor.as_ref())
                .await
            {
                Ok(page) => {
                    self.resume_cursor = page.next_cursor;
                    for item in page.items {
                        if self.report_tasks.len() >= MAX_REPORT_TASKS {
                            break;
                        }
                        let key = (item.run_id, item.attempt);
                        if !self.active_reports.contains(&key) {
                            self.schedule_delivery_for(key, make_reporter, Vec::new());
                        }
                    }
                }
                Err(_) => tracing::warn!("could not read unacknowledged schedule outcomes"),
            }
        }
        // Use any leftover slots not consumed by persisted reports for remaining fallback entries.
        let remaining_free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if remaining_free > 0 && !self.fallback_outcomes.is_empty() {
            self.schedule_fallback_slice(remaining_free, make_reporter);
        }
    }

    fn schedule_fallback_slice(
        &mut self,
        limit: usize,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut keys: Vec<ReportKey> = match &self.fallback_cursor {
            Some(cursor) => self
                .fallback_outcomes
                .range((Excluded(cursor.clone()), Unbounded))
                .filter(|(k, _)| !self.active_reports.contains(*k))
                .map(|(k, _)| k.clone())
                .take(limit)
                .collect(),
            None => self
                .fallback_outcomes
                .keys()
                .filter(|k| !self.active_reports.contains(*k))
                .take(limit)
                .cloned()
                .collect(),
        };
        if keys.is_empty() && self.fallback_cursor.is_some() {
            keys = self
                .fallback_outcomes
                .keys()
                .filter(|k| !self.active_reports.contains(*k))
                .take(limit)
                .cloned()
                .collect();
        }
        self.fallback_cursor = keys.last().cloned();
        for key in keys {
            if self.report_tasks.len() >= MAX_REPORT_TASKS {
                break;
            }
            self.schedule_delivery_for(key, make_reporter, Vec::new());
        }
    }

    fn dispatch(
        &mut self,
        start: StartScheduleRun,
        admission: StartAdmission,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let key = (start.run_id.clone(), start.attempt);
        match admission {
            StartAdmission::Execute => {
                let (pending, observed) = mpsc::channel(4);
                let (accepted, deadline) = watch::channel(None);
                let timeout = Duration::from_secs(u64::from(start.run_timeout_seconds.seconds()));
                let executor = self.executor.clone();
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
                let persist_clock = self.clock.clone();
                let notices = self.persist_events_tx.clone();
                let persist_stop = self.persist_stop.subscribe();
                self.persist_tasks.spawn(async move {
                    persist_outcomes(
                        persist_store.as_ref(),
                        persist_clock.as_ref(),
                        &start,
                        observed,
                        notices,
                        persist_stop,
                    )
                    .await;
                });
            }
            StartAdmission::Replay(outcomes) if !outcomes.is_empty() => {
                self.schedule_delivery_for(key, make_reporter, outcomes);
            }
            StartAdmission::Replay(_) | StartAdmission::Full => {}
        }
    }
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
