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
            self.report(&start.run_id, ScheduleRunOutcome::TurnFinished {}, reporter)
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
            ChannelCalls(incoming),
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
        accepted_at: start.due_at,
    }
}

fn whole_run(start: &StartScheduleRun) -> [ScheduleRunOutcome; 2] {
    [accepted(start), ScheduleRunOutcome::TurnFinished {}]
}

/// A run that takes an hour at most, so no test reaches its own deadline.
pub(super) fn hour_long(ordinal: u16) -> StartScheduleRun {
    StartScheduleRun {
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

#[tokio::test]
async fn forty_runs_due_at_one_mark_all_start() {
    // Arrange
    let mac = Mac::running().await;

    // Act: none of them ends while the others are offered.
    let mut refused = Vec::new();
    for ordinal in 1..=40 {
        if mac.offer(&hour_long(ordinal)).await != StartScheduleRunAdmission::Accepted {
            refused.push(ordinal);
        }
    }
    mac.settle().await;

    // Assert
    assert_eq!(refused, Vec::<u16>::new());
    assert_eq!(mac.session.accepted.load(Ordering::SeqCst), 40);
    mac.stop().await;
}

#[tokio::test]
async fn an_end_is_saved_although_its_start_reached_central_before_the_disk() {
    // Arrange: Central hears of the accepted turn directly, because the disk refuses it. Then
    // the disk works again and the link is gone.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::RefusesWrites);
    mac.offer(&start).await;
    mac.settle().await;
    assert_eq!(mac.central.knows(&start), [accepted(&start)]);
    mac.link_takes(0);
    mac.disk.is(DiskState::Works);

    // Act: the turn ends, and the Router stops.
    mac.session.finish.notify_one();
    mac.settle().await;
    let stopped = mac.stop().await;

    // Assert: Central knows the start, and the next Router has the end to report.
    assert_eq!(
        stopped.saved(&start).await,
        [ScheduleRunOutcome::TurnFinished {}]
    );
}

#[tokio::test]
async fn an_end_that_comes_while_its_start_is_on_the_wire_is_not_stranded() {
    // Arrange: the disk refuses, and the report of the start hangs on the wire.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::RefusesWrites);
    mac.central
        .wire
        .forget_permits(tokio::sync::Semaphore::MAX_PERMITS);
    mac.offer(&start).await;
    mac.settle().await;

    // Act: the run ends meanwhile, Central takes the start and nothing more, the disk recovers.
    mac.session.finish.notify_one();
    mac.settle().await;
    mac.link_takes(1);
    mac.central.wire.add_permits(1);
    mac.settle().await;
    assert_eq!(mac.central.knows(&start), [accepted(&start)]);
    mac.disk.is(DiskState::Works);
    let stopped = mac.stop().await;

    // Assert
    assert_eq!(
        stopped.saved(&start).await,
        [ScheduleRunOutcome::TurnFinished {}]
    );
}

#[tokio::test]
async fn an_end_reaches_central_while_the_disk_can_be_neither_read_nor_written() {
    // Arrange: the start is on disk and known to Central.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.offer(&start).await;
    mac.settle().await;
    mac.disk.is(DiskState::Dead);

    // Act
    mac.session.finish.notify_one();
    mac.settle().await;

    // Assert: at once, without a second passing.
    assert_eq!(mac.central.knows(&start), whole_run(&start));
    mac.stop().await;
}

#[tokio::test]
async fn a_stop_tells_central_what_a_dead_disk_does_not_take() {
    // Arrange: a whole run that neither the disk nor Central could take.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes(0);
    mac.disk.is(DiskState::Dead);
    mac.offer(&start).await;
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act: the link comes back just before the stop.
    mac.link_takes(LINK_UP);
    let stopped = mac.stop().await;

    // Assert
    assert_eq!(stopped.central.knows(&start), whole_run(&start));
}

#[tokio::test]
async fn a_stop_lets_a_slow_central_finish_its_answers() {
    for disk in [DiskState::Dead, DiskState::Locked] {
        // Arrange: a whole run that nobody has, and a Central that needs 1.2 seconds each time.
        let mac = Mac::running().await;
        let start = hour_long(1);
        mac.link_takes(0);
        mac.disk.is(disk);
        mac.offer(&start).await;
        mac.session.finish.notify_one();
        mac.settle().await;
        mac.central.answers_in(Duration::from_millis(1_200));
        mac.link_takes(LINK_UP);

        // Act
        let stopped = mac.stop().await;

        // Assert
        assert_eq!(stopped.central.knows(&start), whole_run(&start), "{disk:?}");
    }
}

#[tokio::test]
async fn an_end_nobody_takes_is_offered_again_at_a_pace() {
    // Arrange: Central takes the start and nothing more, and the disk takes nothing.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::Dead);
    mac.link_takes(1);
    mac.offer(&start).await;
    mac.session.finish.notify_one();
    mac.settle().await;
    let asked = mac.central.asked.load(Ordering::SeqCst);

    // Act: nothing changes for a minute.
    mac.pass_seconds(60).await;

    // Assert: at most one offer for each round of five seconds.
    let again = mac.central.asked.load(Ordering::SeqCst) - asked;
    assert!((1..=13).contains(&again), "{again} offers in a minute");
    mac.stop().await;
}

#[tokio::test]
async fn a_stop_waits_a_moment_for_the_disk_to_take_an_unsaved_end() {
    // Arrange: a finished turn whose end the disk refuses, with no link to Central.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes(0);
    mac.offer(&start).await;
    mac.settle().await;
    mac.disk.is(DiskState::RefusesWrites);
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act: the disk takes writes again two seconds into the stop.
    let disk = mac.disk.clone();
    let clock = mac.clock.clone();
    let recovers = clock.monotonic_now().after(Duration::from_secs(2));
    let recovery = tokio::spawn(async move {
        clock.sleep_until(recovers).await;
        disk.is(DiskState::Works);
    });
    let stopped = mac.stop().await;
    recovery.await.unwrap();

    // Assert
    assert_eq!(stopped.saved(&start).await, whole_run(&start));
}

#[tokio::test]
async fn a_stop_with_forty_runs_on_a_locked_disk_still_tells_central_in_time() {
    // Arrange: every call to the disk costs a second, and the link was gone until now.
    let mac = Mac::running().await;
    mac.link_takes(0);
    let starts: Vec<_> = (1..=40).map(hour_long).collect();
    for start in &starts {
        mac.offer(start).await;
    }
    mac.settle().await;
    mac.disk.is(DiskState::Locked);
    for _ in &starts {
        mac.session.finish.notify_one();
        mac.settle().await;
    }
    mac.link_takes(LINK_UP);

    // Act
    let stopped = mac.stop().await;

    // Assert: inside the five seconds after which the link unit is cut off.
    assert!(stopped.took < UNIT_IS_CUT_OFF, "{:?}", stopped.took);
    for start in &starts {
        assert_eq!(stopped.central.knows(start), whole_run(start));
    }
}

#[tokio::test]
async fn a_run_that_neither_the_disk_nor_central_took_is_named_in_the_log_in_time() {
    for disk in [DiskState::Dead, DiskState::Locked] {
        // Arrange: one run with its end unsaved, and one that is safe.
        let named = NamedInTheLog::default();
        let _log = tracing::subscriber::set_default(named.clone());
        let mac = Mac::running().await;
        let (safe, lost) = (hour_long(1), hour_long(2));
        mac.offer(&safe).await;
        mac.session.finish.notify_one();
        mac.settle().await;
        mac.offer(&lost).await;
        mac.settle().await;
        mac.link_takes(0);
        mac.disk.is(disk);
        mac.session.finish.notify_one();
        mac.settle().await;

        // Act
        let stopped = mac.stop().await;

        // Assert
        assert!(
            stopped.took < UNIT_IS_CUT_OFF,
            "{disk:?}: {:?}",
            stopped.took
        );
        assert_eq!(*named.0.lock().unwrap(), [lost.run_id.as_str()], "{disk:?}");
    }
}
