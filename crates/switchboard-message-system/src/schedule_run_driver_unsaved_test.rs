#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! No scheduled run is refused for the number of runs, and no outcome is lost because the disk
//! did not take it at once.

use std::sync::atomic::{AtomicUsize, Ordering};

use router_clock::ManualClock;
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, PendingScheduleAttempt, PendingScheduleCursor, PendingSchedulePage,
    ScheduleAttemptStore, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
};
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};

use super::*;
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};

struct ChannelCalls(mpsc::UnboundedReceiver<ReceivedCall>);

impl MacCallSource for ChannelCalls {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>> {
        Box::pin(self.0.recv())
    }

    fn refuse_the_rest(&mut self) {
        self.0.close();
    }
}

/// Sessions that accept their turn at once and finish it when told to, oldest turn first.
#[derive(Default)]
pub(super) struct TurnUntilTold {
    pub(super) accepted: AtomicUsize,
    pub(super) finish: Notify,
    /// Everything the sessions reported, in order.
    pub(super) reported: std::sync::Mutex<Vec<(ScheduleRunId, ScheduleRunOutcome)>>,
}

impl TurnUntilTold {
    async fn report(
        &self,
        run_id: &ScheduleRunId,
        outcome: ScheduleRunOutcome,
        reporter: &dyn ScheduleRunReporter,
    ) {
        self.reported
            .lock()
            .unwrap()
            .push((run_id.clone(), outcome.clone()));
        reporter.report(outcome).await;
    }
}

impl ScheduleRunExecutionPort for TurnUntilTold {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            self.report(&start.run_id, accepted(&start), reporter).await;
            self.accepted.fetch_add(1, Ordering::SeqCst);
            self.finish.notified().await;
            self.report(&start.run_id, ScheduleRunOutcome::finished(), reporter)
                .await;
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DiskState {
    Works,
    /// Takes no outcome, but can be read.
    RefusesWrites,
    /// Neither read nor written.
    Dead,
    /// Every call waits a second for the lock and then fails, as SQLite does.
    Locked,
}

/// The attempt store on a disk in the state the test puts it in. Claims always work, so that a
/// run can begin.
pub(super) struct UnsteadyDisk {
    inner: Mutex<ScheduleAttemptStore>,
    clock: Arc<ManualClock>,
    state: std::sync::Mutex<DiskState>,
    /// Calls SQLite is working on. It does so in real time, so the test clock must not run on
    /// meanwhile.
    working: AtomicUsize,
}

struct SqliteCall<'disk>(&'disk AtomicUsize);

impl Drop for SqliteCall<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl UnsteadyDisk {
    pub(super) fn is(&self, state: DiskState) {
        *self.state.lock().unwrap() = state;
    }

    fn sqlite_call(&self) -> SqliteCall<'_> {
        self.working.fetch_add(1, Ordering::SeqCst);
        SqliteCall(&self.working)
    }

    async fn answers(&self, writing: bool) -> Result<(), ScheduleAttemptStoreError> {
        let state = *self.state.lock().unwrap();
        match state {
            DiskState::Works => return Ok(()),
            DiskState::RefusesWrites if !writing => return Ok(()),
            DiskState::RefusesWrites | DiskState::Dead => {}
            DiskState::Locked => {
                let unlocked = self.clock.monotonic_now().after(Duration::from_secs(1));
                self.clock.sleep_until(unlocked).await;
            }
        }
        Err(ScheduleAttemptStoreError::Storage(
            sqlx::Error::PoolTimedOut,
        ))
    }
}

impl ScheduleAttemptStorePort for UnsteadyDisk {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let _working = self.sqlite_call();
            self.inner.admit(start, now).await
        })
    }

    fn record<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.answers(true).await?;
            let _working = self.sqlite_call();
            self.inner.record(run_id, attempt, outcome, now).await
        })
    }

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.answers(true).await?;
            let _working = self.sqlite_call();
            self.inner
                .mark_acknowledged(run_id, attempt, count, now)
                .await
        })
    }

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.answers(false).await?;
            let _working = self.sqlite_call();
            self.inner.pending_for(run_id, attempt).await
        })
    }

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            self.answers(false).await?;
            let _working = self.sqlite_call();
            self.inner.unacknowledged(limit, after).await
        })
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            let _working = self.sqlite_call();
            self.inner.prune(now).await
        })
    }
}

/// Central, which takes the next `takes` reports before the link is gone.
pub(super) struct Central {
    pub(super) takes: AtomicUsize,
    /// A report on the wire waits here while the test holds the only permit.
    pub(super) wire: tokio::sync::Semaphore,
    clock: Arc<ManualClock>,
    /// How long Central takes for each answer.
    answers_in: std::sync::Mutex<Duration>,
    /// Reports that were sent, answered or not.
    asked: AtomicUsize,
    /// What Central answered for, in order.
    pub(super) knows: std::sync::Mutex<Vec<(ScheduleRunId, ScheduleRunOutcome)>>,
}

impl Central {
    pub(super) fn answers_in(&self, time: Duration) {
        *self.answers_in.lock().unwrap() = time;
    }

    pub(super) fn knows(&self, start: &StartScheduleRun) -> Vec<ScheduleRunOutcome> {
        let mut known = Vec::new();
        for (run_id, outcome) in self.knows.lock().unwrap().iter() {
            if *run_id == start.run_id && !known.contains(outcome) {
                known.push(outcome.clone());
            }
        }
        known
    }
}

/// One run's way to Central.
struct Link {
    central: Arc<Central>,
    run_id: ScheduleRunId,
}

impl OutboundDelivery for Link {
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let _on_the_wire = self.central.wire.acquire().await;
            self.central.asked.fetch_add(1, Ordering::SeqCst);
            let time = *self.central.answers_in.lock().unwrap();
            if !time.is_zero() {
                let answer = self.central.clock.monotonic_now().after(time);
                self.central.clock.sleep_until(answer).await;
            }
            let taken = self
                .central
                .takes
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok();
            if taken {
                self.central
                    .knows
                    .lock()
                    .unwrap()
                    .push((self.run_id.clone(), outcome));
            }
            taken
        })
    }
}

pub(super) const LINK_UP: usize = 1_000_000;
/// The driver's part of `STOP_BUDGETS`: the link unit is aborted then.
pub(super) const UNIT_IS_CUT_OFF: Duration = Duration::from_secs(5);

/// One Mac's schedule driver with a disk, a Central and a clock the test controls.
pub(super) struct Mac {
    pub(super) clock: Arc<ManualClock>,
    pub(super) disk: Arc<UnsteadyDisk>,
    pub(super) session: Arc<TurnUntilTold>,
    pub(super) central: Arc<Central>,
    calls: mpsc::UnboundedSender<ReceivedCall>,
    stop: watch::Sender<bool>,
    driver: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}

/// What is left when the Router is gone.
pub(super) struct Stopped {
    disk: Arc<UnsteadyDisk>,
    pub(super) central: Arc<Central>,
    pub(super) took: Duration,
    _directory: tempfile::TempDir,
}

impl Stopped {
    /// What the next Router finds to report for `start`. Read on the connection that is open: a
    /// second one can meet the first while SQLite closes it.
    pub(super) async fn saved(&self, start: &StartScheduleRun) -> Vec<ScheduleRunOutcome> {
        self.disk
            .inner
            .pending_for(&start.run_id, start.attempt)
            .await
            .unwrap()
            .map(|pending| pending.outcomes)
            .unwrap_or_default()
    }
}

impl Mac {
    pub(super) async fn running() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MACHINE_LOCAL_DATABASE);
        let clock = Arc::new(ManualClock::new(scheduled_start(1).due_at));
        let disk = Arc::new(UnsteadyDisk {
            inner: Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()),
            clock: clock.clone(),
            state: std::sync::Mutex::new(DiskState::Works),
            working: 0.into(),
        });
        let session = Arc::new(TurnUntilTold::default());
        let central = Arc::new(Central {
            takes: LINK_UP.into(),
            wire: tokio::sync::Semaphore::new(tokio::sync::Semaphore::MAX_PERMITS),
            clock: clock.clone(),
            answers_in: Default::default(),
            asked: 0.into(),
            knows: Default::default(),
        });
        let (calls, incoming) = mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(false);
        let reached = central.clone();
        let driver = tokio::spawn(run_schedule_calls_with_reporter(
            (ChannelCalls(incoming), futures_util::stream::pending()),
            this_mac(),
            session.clone(),
            clock.clone(),
            disk.clone(),
            stopped,
            move |run_id, _| {
                Arc::new(Link {
                    central: reached.clone(),
                    run_id,
                }) as Arc<dyn OutboundDelivery>
            },
        ));
        Self {
            clock,
            disk,
            session,
            central,
            calls,
            stop,
            driver,
            _directory: directory,
        }
    }

    pub(super) fn link_takes(&self, reports: usize) {
        self.central.takes.store(reports, Ordering::SeqCst);
    }

    pub(super) async fn offer(&self, start: &StartScheduleRun) -> StartScheduleRunAdmission {
        let (reply, answered) = oneshot::channel();
        self.calls
            .send(ReceivedCall {
                request: Box::new(MacCall::StartScheduleRun(start_schedule_run_envelope(
                    this_mac().organization_id,
                    start.clone(),
                ))),
                reply: Box::new(move |result| {
                    let _ = reply.send(result);
                }),
            })
            .unwrap();
        let Ok(MacCallReply::StartScheduleRun(receipt)) = answered.await.unwrap() else {
            panic!("the start is answered with its receipt")
        };
        receipt.body.admission
    }

    /// Lets every task that can move without the clock do so.
    pub(super) async fn settle(&self) {
        loop {
            for _ in 0..64 {
                tokio::task::yield_now().await;
            }
            if self.disk.working.load(Ordering::SeqCst) == 0 {
                return;
            }
        }
    }

    pub(super) async fn pass_seconds(&self, seconds: u64) {
        for _ in 0..seconds {
            self.settle().await;
            self.clock.advance(Duration::from_secs(1)).unwrap();
        }
        self.settle().await;
    }

    pub(super) async fn stop(self) -> Stopped {
        const STEP: Duration = Duration::from_millis(100);
        self.stop.send_replace(true);
        let mut took = Duration::ZERO;
        loop {
            self.settle().await;
            if self.driver.is_finished() {
                break;
            }
            assert!(took.as_secs() < 60, "the stop must end by itself");
            self.clock.advance(STEP).unwrap();
            took += STEP;
        }
        self.driver.await.unwrap();
        Stopped {
            disk: self.disk,
            central: self.central,
            took,
            _directory: self._directory,
        }
    }
}

fn this_mac() -> ScheduleRunTarget {
    ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    }
}

pub(super) fn accepted(start: &StartScheduleRun) -> ScheduleRunOutcome {
    ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: start.due_at,
    }
}

fn whole_run(start: &StartScheduleRun) -> [ScheduleRunOutcome; 2] {
    [accepted(start), ScheduleRunOutcome::finished()]
}

/// A run that takes an hour at most, so no test reaches its own deadline.
pub(super) fn hour_long(ordinal: u16) -> StartScheduleRun {
    StartScheduleRun {
        fresh_launch: None,
        run_timeout_seconds: 3_600.try_into().unwrap(),
        ..scheduled_start(ordinal)
    }
}

/// The runs named in the log as lost.
#[derive(Clone, Default)]
struct NamedInTheLog(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for NamedInTheLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::ERROR
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

impl tracing::field::Visit for NamedInTheLog {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "run_id" {
            self.0.lock().unwrap().push(value.to_owned());
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

#[path = "schedules/schedule_unsaved_outcomes_test.rs"]
mod unsaved_outcomes;
