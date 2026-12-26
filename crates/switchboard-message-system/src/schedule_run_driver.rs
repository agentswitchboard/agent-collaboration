#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Admits schedule attempts and reports their ordered outcomes. It refuses no run for the number
//! of runs already going (owner, 24 December: "remove the limits").

use central_link_protocol::{
    LinkCallRefusal, MacCallReply,
    schedule_rpc::{ScheduleRunOutcome, ScheduleRunTarget, StartScheduleRun},
};
#[cfg(test)]
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use switchboard_machine_core_store::{
    PendingScheduleCursor, PendingSchedulePage, ScheduleAttemptStoreError,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};
use workspace_model::s4b_schedule_wire::StartFailureReason;

use crate::CentralWorkPort;
use crate::schedule_attempt_book::{ScheduleAttemptStorePort, StartAdmission, lock_budget_for};
use crate::schedule_run_port::ScheduleRunExecutionPort;
use crate::schedule_run_reporter::{
    MacCallSource, OutboundDelivery, PersistNotice, ReceivedCall, ReportKey, ReportTaskDone,
    Reporter, deliver_for_key, flush_fallback_entries, observe_attempt, persist_outcomes,
    validate_start,
};

/// How many reports are on their way to Central at once. The others wait for the next round;
/// none is refused or lost.
const MAX_REPORT_TASKS: usize = 32;
const REPORT_RESUME_BACKOFF: Duration = Duration::from_secs(5);
/// How long a stop keeps trying to save outcomes the disk did not take. The Router gives its
/// whole stop ten seconds; after half of it the others need the rest.
const STOP_SAVE_BUDGET: Duration = Duration::from_secs(5);
const STOP_SAVE_BACKOFF: Duration = Duration::from_secs(1);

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
            Some(joined) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {
                if let Ok(key) = joined {
                    driver.dispatched_handoffs.remove(&key);
                }
            }
            Some(_) = driver.persist_tasks.join_next(), if !driver.persist_tasks.is_empty() => {}
            Some(notice) = driver.persist_events_rx.recv() => {
                driver.handle_persist_notice(notice, &make_reporter);
            }
            Some(joined) = driver.admit_tasks.join_next(), if !driver.admit_tasks.is_empty() => {
                if let Ok(admitted) = joined {
                    driver.finish_admit_task(admitted, &make_reporter);
                }
            }
            Some(joined) = driver.fallback_flush_tasks.join_next(), if !driver.fallback_flush_tasks.is_empty() => {
                if let Ok(flushed) = joined {
                    driver.finish_fallback_flush(flushed);
                }
            }
            Some(joined) = driver.resume_scan_tasks.join_next(), if !driver.resume_scan_tasks.is_empty() => {
                if let Ok(page) = joined {
                    driver.finish_resume_scan(page, &make_reporter);
                }
            }
            Some(_) = driver.prune_tasks.join_next(), if !driver.prune_tasks.is_empty() => {}
            Some(joined) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                if let Ok(done) = joined {
                    let progressed = driver.finish_report_task(done, &make_reporter);
                    if progressed {
                        driver.resume_unacknowledged(&make_reporter);
                    }
                }
            }
            () = driver.clock.sleep_until(next_resume) => {
                driver.resume_unacknowledged(&make_reporter);
                next_resume = driver.clock.monotonic_now().after(REPORT_RESUME_BACKOFF);
            }
            () = driver.clock.sleep_until(next_prune) => {
                driver.spawn_prune();
                next_prune = driver.clock.monotonic_now().after(Duration::from_secs(86400));
            }
            incoming = calls.next_call() => {
                let Some(ReceivedCall { request, reply }) = incoming else {
                    driver.drain_and_flush_on_stop().await;
                    return;
                };
                let (start, receipt) = match validate_start(&this_mac, *request).await {
                    Ok(start) => start,
                    Err(reason) => {
                        reply(Err(reason));
                        continue;
                    }
                };
                // Spawn admission off the intake loop so overlapping calls start their bounded
                // lock timer immediately on arrival instead of queueing serially behind each other.
                driver.spawn_admit(start, receipt, reply);
            }
        }
    }
}

struct AdmittedCall {
    start: StartScheduleRun,
    receipt: MacCallReply,
    reply: Box<dyn FnOnce(Result<MacCallReply, LinkCallRefusal>) + Send>,
    admission: Result<StartAdmission, ScheduleAttemptStoreError>,
}

struct AttemptDriver {
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    // Independently polled Tokio tasks prevent SQLite mutex self-deadlock and keep
    // at most one ordered delivery task active per (run_id, attempt).
    jobs: JoinSet<ReportKey>,
    dispatched_handoffs: BTreeMap<ReportKey, Arc<AtomicBool>>,
    admit_tasks: JoinSet<AdmittedCall>,
    persist_tasks: JoinSet<()>,
    persist_stop: watch::Sender<bool>,
    fallback_flush_tasks: JoinSet<Vec<(ReportKey, Vec<ScheduleRunOutcome>)>>,
    resume_scan_tasks: JoinSet<Result<PendingSchedulePage, ScheduleAttemptStoreError>>,
    prune_tasks: JoinSet<()>,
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
            dispatched_handoffs: BTreeMap::new(),
            admit_tasks: JoinSet::new(),
            persist_tasks: JoinSet::new(),
            persist_stop,
            fallback_flush_tasks: JoinSet::new(),
            resume_scan_tasks: JoinSet::new(),
            prune_tasks: JoinSet::new(),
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

    fn spawn_admit(
        &mut self,
        start: StartScheduleRun,
        receipt: MacCallReply,
        reply: Box<dyn FnOnce(Result<MacCallReply, LinkCallRefusal>) + Send>,
    ) {
        if lock_budget_for(&start).is_none() {
            reply(Err(LinkCallRefusal::CentralFault));
            return;
        }
        let store = self.attempt_store.clone();
        let now = self.clock.utc_now();
        self.admit_tasks.spawn(async move {
            let admission = store.admit(&start, now).await;
            AdmittedCall {
                start,
                receipt,
                reply,
                admission,
            }
        });
    }

    fn finish_admit_task(
        &mut self,
        admitted: AdmittedCall,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let AdmittedCall {
            start,
            receipt,
            reply,
            admission,
        } = admitted;
        let admission = match admission {
            Ok(StartAdmission::StoreBusy) | Err(_) => {
                reply(Err(LinkCallRefusal::CentralFault));
                return;
            }
            Ok(admission) => admission,
        };
        // The claim is already persisted for Execute; dispatch even if the receipt
        // frame drops so the claimed attempt is never stranded with empty outcomes.
        reply(Ok(receipt));
        self.dispatch(start, admission, make_reporter);
    }

    fn handle_persist_notice(
        &mut self,
        notice: PersistNotice,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let key = match notice {
            PersistNotice::Persisted(key) => key,
            PersistNotice::Unpersisted { key, outcomes } => {
                self.keep_unsaved(key.clone(), outcomes);
                key
            }
        };
        self.schedule_delivery_for(key, make_reporter, Vec::new());
    }

    /// Keeps a run's outcomes that are not on disk yet, in the order they happened.
    fn keep_unsaved(&mut self, key: ReportKey, outcomes: Vec<ScheduleRunOutcome>) {
        let queue = self.fallback_outcomes.entry(key).or_default();
        for outcome in outcomes {
            if !queue.contains(&outcome) {
                queue.push(outcome);
            }
        }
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

    async fn record_unstarted_claim(&mut self, key: ReportKey) {
        let failed = ScheduleRunOutcome::StartFailed {
            reason: StartFailureReason::MacOffline,
        };
        if self
            .attempt_store
            .record(&key.0, key.1, &failed, self.clock.utc_now())
            .await
            .is_err()
        {
            self.keep_unsaved(key, vec![failed]);
        }
    }

    async fn drain_and_flush_on_stop(&mut self) {
        // Quiesce observers so their channels close, wake persist workers from retry backoff,
        // and settle any committed claims proven never to have entered provider execution.
        self.jobs.abort_all();
        while self.jobs.join_next().await.is_some() {}
        for (key, invoked) in std::mem::take(&mut self.dispatched_handoffs) {
            if !invoked.load(Ordering::SeqCst) {
                self.record_unstarted_claim(key).await;
            }
        }
        self.fallback_flush_tasks.abort_all();
        while self.fallback_flush_tasks.join_next().await.is_some() {}
        self.resume_scan_tasks.abort_all();
        while self.resume_scan_tasks.join_next().await.is_some() {}
        self.prune_tasks.abort_all();
        while self.prune_tasks.join_next().await.is_some() {}
        while let Some(joined) = self.admit_tasks.join_next().await {
            let Ok(admitted) = joined else { continue };
            (admitted.reply)(Err(LinkCallRefusal::CentralFault));
            if matches!(admitted.admission, Ok(StartAdmission::Execute)) {
                self.record_unstarted_claim((admitted.start.run_id, admitted.start.attempt))
                    .await;
            }
        }
        self.persist_stop.send_replace(true);
        while self.persist_tasks.join_next().await.is_some() {}
        while let Ok(notice) = self.persist_events_rx.try_recv() {
            if let PersistNotice::Unpersisted { key, outcomes } = notice {
                self.keep_unsaved(key, outcomes);
            }
        }
        self.save_the_rest_before_stopping().await;
    }

    async fn save_the_rest_before_stopping(&mut self) {
        let ends = self.clock.monotonic_now().after(STOP_SAVE_BUDGET);
        loop {
            let entries = self.fallback_outcomes.clone().into_iter().collect();
            let flushed =
                flush_fallback_entries(self.attempt_store.as_ref(), self.clock.as_ref(), entries)
                    .await;
            self.finish_fallback_flush(flushed);
            let next = self.clock.monotonic_now().after(STOP_SAVE_BACKOFF);
            if self.fallback_outcomes.is_empty() || next > ends {
                break;
            }
            self.clock.sleep_until(next).await;
        }
        for ((run_id, attempt), outcomes) in &self.fallback_outcomes {
            tracing::error!(
                run_id = run_id.as_str(),
                attempt = attempt.get(),
                outcomes = ?outcomes.iter().map(ScheduleRunOutcome::kind).collect::<Vec<_>>(),
                "stopping without the outcomes of a scheduled run: the disk did not take them and \
                 Central could not be told"
            );
        }
    }

    #[cfg(test)]
    fn admit<'a>(
        &'a self,
        start: &'a StartScheduleRun,
    ) -> BoxFuture<'a, Result<StartAdmission, ScheduleAttemptStoreError>> {
        self.attempt_store.admit(start, self.clock.utc_now())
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

    fn spawn_prune(&mut self) {
        if !self.prune_tasks.is_empty() {
            return;
        }
        let store = self.attempt_store.clone();
        let now = self.clock.utc_now();
        self.prune_tasks.spawn(async move {
            if store.prune(now).await.is_err() {
                tracing::warn!("could not prune retained schedule attempts");
            }
        });
    }

    fn resume_unacknowledged(
        &mut self,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        // Keep all periodic SQLite work off the intake loop so StartScheduleRun intake stays
        // responsive even when SQLite is contended.
        self.spawn_fallback_flush();
        let total_free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if total_free == 0 {
            return;
        }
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
        if persisted_slots > 0 && self.resume_scan_tasks.is_empty() {
            let store = self.attempt_store.clone();
            let cursor = self.resume_cursor;
            self.resume_scan_tasks
                .spawn(async move { store.unacknowledged(persisted_slots, cursor.as_ref()).await });
        }
    }

    fn finish_resume_scan(
        &mut self,
        result: Result<PendingSchedulePage, ScheduleAttemptStoreError>,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        match result {
            Ok(page) => {
                let mut skipped = false;
                for item in page.items {
                    if self.report_tasks.len() >= MAX_REPORT_TASKS {
                        skipped = true;
                        break;
                    }
                    let key = (item.run_id, item.attempt);
                    if !self.active_reports.contains(&key) {
                        self.schedule_delivery_for(key, make_reporter, Vec::new());
                    }
                }
                if !skipped {
                    self.resume_cursor = page.next_cursor;
                }
            }
            Err(_) => tracing::warn!("could not read unacknowledged schedule outcomes"),
        }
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
                let invoked = Arc::new(AtomicBool::new(false));
                self.dispatched_handoffs
                    .insert(key.clone(), Arc::clone(&invoked));
                let job_key = key;
                self.jobs.spawn(async move {
                    observe_attempt(
                        executor.as_ref(),
                        execution,
                        clock.as_ref(),
                        pending,
                        accepted,
                        deadline,
                        timeout,
                        invoked,
                    )
                    .await;
                    job_key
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
            StartAdmission::Replay(_) | StartAdmission::StoreBusy => {}
        }
    }
}

#[cfg(test)]
#[path = "schedule_run_driver_test.rs"]
mod tests;
