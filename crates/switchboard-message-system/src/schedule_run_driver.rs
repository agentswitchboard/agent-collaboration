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
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use router_clock::{RuntimeClock, timeout_at};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use switchboard_central_link::{
    central_call_lane::CentralCallHandle, mac_call_lane::MacCallHandle,
};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use switchboard_machine_core_store::{
    PendingScheduleCursor, PendingSchedulePage, ScheduleAttemptStoreError,
};
use tokio::{
    sync::{Semaphore, mpsc, watch},
    task::JoinSet,
};
use workspace_model::s4b_schedule_wire::StartFailureReason;

use crate::schedule_attempt_book::{ScheduleAttemptStorePort, StartAdmission, lock_budget_for};
use crate::schedule_kept_outcomes::{KeptOutcomes, KeptRun, ReportKey};
use crate::schedule_run_port::ScheduleRunExecutionPort;
use crate::schedule_run_reporter::{
    HeardOutcome, MacCallSource, OutboundDelivery, ReceivedCall, ReportTaskDone, Reporter,
    deliver_for_key, observe_attempt, save_runs, tell_until_known, validate_start,
};

/// How many reports are on their way to Central at once. The others wait for the next round;
/// none is refused or lost.
const MAX_REPORT_TASKS: usize = 32;
/// How many reports are in the lane to Central at once: half of its eight places. The others wait
/// for the next free one, and an agent's own call still finds the lane open during a burst.
const REPORTS_IN_THE_LANE: usize = 4;
fn schedule_reconnects(central: CentralCallHandle) -> impl futures_util::Stream<Item = ()> {
    let registrations = crate::RegisteredLinkWatcher::for_unit(central);
    futures_util::stream::unfold(registrations, |mut changes| async move {
        changes.next_reconnect().await?;
        Some(((), changes))
    })
}

async fn retry_local_scan(clock: &dyn RuntimeClock) {
    clock.sleep_for(Duration::from_secs(5)).await;
}

async fn wait_for_prune(clock: &dyn RuntimeClock, at: router_clock::ClockInstant) {
    clock.sleep_until(at).await;
}

/// How long a stop keeps bringing outcomes to the disk or to Central. The whole link unit has five
/// seconds to stop (`STOP_BUDGETS.driver`) and is cut off then; the link itself needs the rest.
const STOP_BUDGET: Duration = Duration::from_secs(4);
/// How long a stop waits before it asks the disk again, or Central about the same run.
const STOP_RETRY: Duration = Duration::from_secs(1);

pub(crate) async fn run_schedule_calls(
    calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    central: CentralCallHandle,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    stop: watch::Receiver<bool>,
) {
    let reconnects = schedule_reconnects(central.clone());
    let calls = (calls, central.clone());
    let report_target = this_mac.clone();
    let places = Arc::new(Semaphore::new(REPORTS_IN_THE_LANE));
    let make_reporter =
        move |run_id: ScheduleRunId, attempt: StartAttempt| -> Arc<dyn OutboundDelivery> {
            Arc::new(Reporter {
                central: central.clone(),
                places: places.clone(),
                target: report_target.clone(),
                run_id,
                attempt,
            })
        };
    run_schedule_calls_with_reporter(
        (calls, reconnects),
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
    (mut calls, reconnects): (impl MacCallSource, impl futures_util::Stream<Item = ()>),
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    mut stop: watch::Receiver<bool>,
    make_reporter: impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
) {
    let mut driver = AttemptDriver::new(executor, clock, attempt_store);
    driver.owed = calls.report_slot();
    let initial_store = driver.attempt_store.clone();
    let mut recovery = initial_store.accepted_without_terminal();
    let mut scanning = true;
    let mut next_prune = driver.clock.monotonic_now();
    tokio::pin!(reconnects);
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                calls.refuse_the_rest();
                driver.finish_on_stop(&make_reporter).await;
                return;
            }
            rows = &mut recovery, if scanning => {
                match rows {
                    Ok(rows) => {
                        // The scan owns replay of already-saved acceptances. Start it before
                        // recovery seeds the same keys in memory for tracking later outcomes.
                        scanning = false;
                        driver.resume_unacknowledged(&make_reporter);
                        driver.recover(rows);
                    }
                    Err(_)=> {
                        tracing::warn!("retrying scheduled recovery scan");
                        let clock=driver.clock.clone();
                        let store=initial_store.clone();
                        recovery=Box::pin(async move {
                            retry_local_scan(clock.as_ref()).await;
                            store.accepted_without_terminal().await
                        });
                    }
                }
            }
            // Before the jobs: a run's last outcome is heard before the run counts as over.
            Some(heard) = driver.heard_rx.recv() => driver.hear(heard),
            Some(joined) = driver.jobs.join_next(), if !driver.jobs.is_empty() => {
                if let Ok(key) = joined {
                    driver.finish_job(&key);
                }
            }
            Some(joined) = driver.admit_tasks.join_next(), if !driver.admit_tasks.is_empty() => {
                if let Ok(admitted) = joined {
                    driver.finish_admit_task(admitted, &make_reporter);
                }
            }
            Some(joined) = driver.save_tasks.join_next(), if !driver.save_tasks.is_empty() => {
                if let Ok(saved) = joined {
                    driver.finish_save(saved, &make_reporter);
                    if driver.scan_pending {
                        driver.resume_unacknowledged(&make_reporter);
                    }
                }
            }
            Some(joined) = driver.resume_scan_tasks.join_next(), if !driver.resume_scan_tasks.is_empty() => {
                if let Ok(page) = joined {
                    driver.finish_resume_scan(page, &make_reporter);
                    // Full pages may contain only damaged rows or active keys.
                    if driver.scan_pending && driver.report_tasks.is_empty() {
                        driver.resume_unacknowledged(&make_reporter);
                    }
                }
            }
            Some(_) = driver.prune_tasks.join_next(), if !driver.prune_tasks.is_empty() => {}
            Some(joined) = driver.report_tasks.join_next(), if !driver.report_tasks.is_empty() => {
                if let Ok(done) = joined {
                    let progressed = driver.finish_report_task(done, &make_reporter);
                    if progressed || driver.scan_pending {
                        driver.resume_unacknowledged(&make_reporter);
                    }
                }
            }
            Some(()) = reconnects.next(), if !scanning => {
                if let Some(owed) = &driver.owed {owed.clear_all();}
                driver.pending_followup.extend(driver.active_reports.iter().cloned());
                driver.resume_scan_tasks = JoinSet::new();
                driver.resume_cursor = None;
                driver.resume_unacknowledged(&make_reporter);
            }
            due = async {
                match &driver.owed {
                    Some(slot) => slot.wait_due_or_fast(driver.clock.as_ref()).await,
                    None => std::future::pending().await,
                }
            }, if !scanning => {
                for key in due {
                    driver.schedule_delivery_for(key, &make_reporter, Vec::new());
                }
                driver.resume_unacknowledged(&make_reporter);
            }
            () = wait_for_prune(driver.clock.as_ref(), next_prune) => {
                driver.spawn_prune();
                next_prune = driver.clock.monotonic_now().after(Duration::from_secs(86400));
            }
            incoming = calls.next_call() => {
                let Some(ReceivedCall { request, reply }) = incoming else {
                    driver.finish_on_stop(&make_reporter).await;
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

#[path = "schedule_startup_recovery.rs"]
mod recovery;

struct AttemptDriver {
    targets: BTreeMap<
        ReportKey,
        watch::Receiver<Option<switchboard_machine_core_store::AcceptedTurnContext>>,
    >,
    revised: HashSet<ReportKey>,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    clock: Arc<dyn RuntimeClock>,
    attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    // Independently polled Tokio tasks prevent SQLite mutex self-deadlock and keep
    // at most one ordered delivery task active per (run_id, attempt).
    jobs: JoinSet<ReportKey>,
    dispatched_handoffs: BTreeMap<ReportKey, Arc<AtomicBool>>,
    admit_tasks: JoinSet<AdmittedCall>,
    /// At most one: it offers the disk everything that is not on it.
    save_tasks: JoinSet<Vec<(ReportKey, usize)>>,
    save_again: bool,
    resume_scan_tasks: JoinSet<Result<PendingSchedulePage, ScheduleAttemptStoreError>>,
    prune_tasks: JoinSet<()>,
    report_tasks: JoinSet<ReportTaskDone>,
    owed: Option<crate::OwedWorkSlot<ReportKey>>,
    active_reports: HashSet<ReportKey>,
    pending_followup: HashSet<ReportKey>,
    kept: KeptOutcomes,
    kept_cursor: Option<ReportKey>,
    prefer_kept_first: bool,
    heard_tx: mpsc::UnboundedSender<HeardOutcome>,
    heard_rx: mpsc::UnboundedReceiver<HeardOutcome>,
    resume_cursor: Option<PendingScheduleCursor>,
    scan_pending: bool,
}

impl AttemptDriver {
    fn new(
        executor: Arc<dyn ScheduleRunExecutionPort>,
        clock: Arc<dyn RuntimeClock>,
        attempt_store: Arc<dyn ScheduleAttemptStorePort>,
    ) -> Self {
        let (heard_tx, heard_rx) = mpsc::unbounded_channel();
        Self {
            executor,
            clock,
            attempt_store,
            jobs: JoinSet::new(),
            targets: BTreeMap::new(),
            revised: HashSet::new(),
            dispatched_handoffs: BTreeMap::new(),
            admit_tasks: JoinSet::new(),
            save_tasks: JoinSet::new(),
            save_again: false,
            resume_scan_tasks: JoinSet::new(),
            prune_tasks: JoinSet::new(),
            report_tasks: JoinSet::new(),
            owed: None,
            active_reports: HashSet::new(),
            pending_followup: HashSet::new(),
            kept: KeptOutcomes::default(),
            kept_cursor: None,
            prefer_kept_first: false,
            heard_tx,
            heard_rx,
            resume_cursor: None,
            scan_pending: false,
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

    fn hear(&mut self, (key, outcome): HeardOutcome) {
        self.keep_observation(key, outcome);
        self.spawn_save();
    }

    fn spawn_save(&mut self) {
        if !self.save_tasks.is_empty() {
            self.save_again = true;
            return;
        }
        self.spawn_save_of(self.kept.unsaved());
    }

    fn spawn_save_of(&mut self, runs: Vec<(ReportKey, KeptRun)>) {
        if runs.is_empty() {
            return;
        }
        let store = self.attempt_store.clone();
        let clock = self.clock.clone();
        self.save_tasks
            .spawn(async move { save_runs(store.as_ref(), clock.as_ref(), runs).await });
    }

    /// The disk has had its turn; now Central hears what it has not heard, saved or not.
    fn finish_save(
        &mut self,
        saved: Vec<(ReportKey, usize)>,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        for (key, count) in saved {
            if let Some(owed) = &self.owed {
                owed.clear_owed(&key);
            }
            if !self.revised.remove(&key) {
                self.kept.saved(&key, count);
            }
            // Saved whole and let go: from here the disk's own list is what Central hears.
            if self.kept.untold(&key).is_none() {
                self.schedule_delivery_for(key, make_reporter, Vec::new());
            }
        }
        self.schedule_kept_slice(MAX_REPORT_TASKS, make_reporter);
        if std::mem::take(&mut self.save_again) {
            self.spawn_save();
        }
    }

    fn finish_report_task(
        &mut self,
        done: ReportTaskDone,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) -> bool {
        self.active_reports.remove(&done.key);
        self.kept.told(&done.key, done.told);
        let had_followup = self.pending_followup.remove(&done.key);
        let retry_now = had_followup || (done.progressed && self.kept.untold(&done.key).is_some());
        if let Some(owed) = &self.owed {
            if done.outstanding && !retry_now {
                owed.retry_after_event(done.key.clone(), self.clock.monotonic_now());
            } else {
                owed.clear_owed(&done.key);
            }
        }
        if retry_now {
            self.schedule_delivery_for(done.key, make_reporter, Vec::new());
        }
        done.progressed
    }

    /// Ends every run's observer and brings what is known to the disk or to Central, all within
    /// one deadline. What neither took is named in the log.
    async fn finish_on_stop(
        &mut self,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let ends = self.clock.monotonic_now().after(STOP_BUDGET);
        let clock = self.clock.clone();
        let _ = timeout_at(
            clock.as_ref(),
            ends,
            self.bring_everything_to_safety(make_reporter),
        )
        .await;
        for ((run_id, attempt), run) in self.kept.unsafe_runs() {
            tracing::error!(
                run_id = run_id.as_str(),
                attempt = attempt.get(),
                outcomes = ?run.outcomes.iter().map(ScheduleRunOutcome::kind).collect::<Vec<_>>(),
                told = run.told,
                "stopping without the outcomes of a scheduled run: neither the disk nor Central \
                 took them"
            );
        }
    }

    /// Asks the disk and Central side by side, so neither has to wait for the other.
    async fn bring_everything_to_safety(
        &mut self,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        self.jobs.abort_all();
        while self.jobs.join_next().await.is_some() {}
        while let Ok((key, outcome)) = self.heard_rx.try_recv() {
            self.keep_observation(key, outcome);
        }
        // Claims proven never to have entered provider execution.
        for (key, invoked) in std::mem::take(&mut self.dispatched_handoffs) {
            if !invoked.load(Ordering::SeqCst) {
                self.keep_unstarted_claim(key);
            }
        }
        self.resume_scan_tasks.abort_all();
        self.prune_tasks.abort_all();
        self.report_tasks.abort_all();
        let clock = self.clock.clone();
        let (answered, mut answers) = mpsc::unbounded_channel();
        let tell = |key: ReportKey, run: KeptRun| {
            let reporter = make_reporter(key.0.clone(), key.1);
            let clock = clock.clone();
            let answered = answered.clone();
            async move {
                tell_until_known(
                    reporter.as_ref(),
                    clock.as_ref(),
                    run,
                    STOP_RETRY,
                    |count| {
                        let _ = answered.send((key.clone(), count));
                    },
                )
                .await;
            }
        };
        let mut telling: FuturesUnordered<_> = self
            .kept
            .unsafe_runs()
            .into_iter()
            .map(|(key, run)| tell(key, run))
            .collect();
        let mut next_save = clock.monotonic_now();
        while !(self.admit_tasks.is_empty() && self.kept.unsafe_runs().is_empty()) {
            tokio::select! {
                biased;
                Some((key, count)) = answers.recv() => self.kept.told(&key, count),
                Some(joined) = self.admit_tasks.join_next(), if !self.admit_tasks.is_empty() => {
                    let Ok(admitted) = joined else { continue };
                    (admitted.reply)(Err(LinkCallRefusal::CentralFault));
                    if matches!(admitted.admission, Ok(StartAdmission::Execute)) {
                        let key = (admitted.start.run_id, admitted.start.attempt);
                        self.keep_unstarted_claim(key.clone());
                        next_save = clock.monotonic_now();
                        if let Some(run) = self.kept.untold(&key).cloned() {
                            telling.push(tell(key, run));
                        }
                    }
                }
                Some(joined) = self.save_tasks.join_next(), if !self.save_tasks.is_empty() => {
                    for (key, count) in joined.unwrap_or_default() {
                        self.kept.saved(&key, count);
                    }
                }
                () = clock.sleep_until(next_save), if self.save_tasks.is_empty() => {
                    next_save = clock.monotonic_now().after(STOP_RETRY);
                    self.spawn_save_of(self.kept.unsafe_runs());
                }
                Some(()) = telling.next(), if !telling.is_empty() => {}
            }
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
            self.scan_pending = true;
            return;
        }
        self.active_reports.insert(key.clone());
        let kept = self.kept.untold(&key).cloned();
        let reporter = make_reporter(key.0.clone(), key.1);
        let store = self.attempt_store.clone();
        let clock = self.clock.clone();
        self.report_tasks.spawn(async move {
            deliver_for_key(
                reporter.as_ref(),
                store.as_ref(),
                clock.as_ref(),
                key,
                kept,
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
        // Keep SQLite recovery work off the intake loop so StartScheduleRun intake stays
        // responsive even when SQLite is contended.
        if !self.scan_pending {
            self.spawn_save();
        }
        let total_free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if total_free == 0 {
            self.scan_pending = true;
            return;
        }
        self.prefer_kept_first = !self.prefer_kept_first;
        let kept_cap = if !self.kept.has_untold() {
            0
        } else if total_free == 1 {
            usize::from(self.prefer_kept_first)
        } else {
            total_free / 2
        };
        self.schedule_kept_slice(kept_cap, make_reporter);
        let persisted_slots = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        if persisted_slots > 0 && self.resume_scan_tasks.is_empty() {
            let store = self.attempt_store.clone();
            self.scan_pending = false;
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
                    if !self.active_reports.contains(&key)
                        && !self.owed.as_ref().is_some_and(|slot| slot.is_waiting(&key))
                    {
                        self.schedule_delivery_for(key, make_reporter, Vec::new());
                    }
                }
                self.scan_pending |= skipped || page.next_cursor.is_some();
                if !skipped {
                    self.resume_cursor = page.next_cursor;
                }
            }
            Err(_) => tracing::warn!("could not read unacknowledged schedule outcomes"),
        }
        let remaining_free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        self.schedule_kept_slice(remaining_free, make_reporter);
    }

    fn schedule_kept_slice(
        &mut self,
        limit: usize,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let free = MAX_REPORT_TASKS.saturating_sub(self.report_tasks.len());
        let keys = self.kept.untold_after(
            self.kept_cursor.as_ref(),
            &self.active_reports,
            limit.min(free),
        );
        if let Some(last) = keys.last() {
            self.kept_cursor = Some(last.clone());
        }
        for key in keys {
            if self.owed.as_ref().is_some_and(|slot| slot.is_waiting(&key)) {
                continue;
            }
            self.schedule_delivery_for(key, make_reporter, Vec::new());
        }
    }
}

#[cfg(test)]
#[path = "schedule_run_driver_test.rs"]
mod tests;
