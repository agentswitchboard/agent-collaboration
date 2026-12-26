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
}

/// A session that accepts its turn at once and finishes it when told to.
#[derive(Default)]
struct TurnUntilTold {
    accepted: AtomicUsize,
    finish: Notify,
}

impl ScheduleRunExecutionPort for TurnUntilTold {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            reporter.report(accepted(&start)).await;
            self.accepted.fetch_add(1, Ordering::SeqCst);
            self.finish.notified().await;
            reporter.report(ScheduleRunOutcome::TurnFinished {}).await;
        })
    }
}

/// The attempt store on a disk that refuses outcomes while `failing` is above zero. Each refused
/// write counts it down; `usize::MAX` never recovers by itself.
struct UnsteadyDisk {
    inner: Mutex<ScheduleAttemptStore>,
    failing: AtomicUsize,
}

impl ScheduleAttemptStorePort for UnsteadyDisk {
    fn admit<'call>(
        &'call self,
        start: &'call StartScheduleRun,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<StartAdmission, ScheduleAttemptStoreError>> {
        self.inner.admit(start, now)
    }

    fn record<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        outcome: &'call ScheduleRunOutcome,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<ScheduleOutcomeWrite, ScheduleAttemptStoreError>> {
        Box::pin(async move {
            match self.failing.load(Ordering::SeqCst) {
                0 => self.inner.record(run_id, attempt, outcome, now).await,
                usize::MAX => Err(ScheduleAttemptStoreError::Corrupt),
                left => {
                    self.failing.store(left - 1, Ordering::SeqCst);
                    Err(ScheduleAttemptStoreError::Corrupt)
                }
            }
        })
    }

    fn mark_acknowledged<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
        count: usize,
        now: Timestamp,
    ) -> BoxFuture<'call, Result<(), ScheduleAttemptStoreError>> {
        self.inner.mark_acknowledged(run_id, attempt, count, now)
    }

    fn pending_for<'call>(
        &'call self,
        run_id: &'call ScheduleRunId,
        attempt: StartAttempt,
    ) -> BoxFuture<'call, Result<Option<PendingScheduleAttempt>, ScheduleAttemptStoreError>> {
        self.inner.pending_for(run_id, attempt)
    }

    fn unacknowledged<'call>(
        &'call self,
        limit: usize,
        after: Option<&'call PendingScheduleCursor>,
    ) -> BoxFuture<'call, Result<PendingSchedulePage, ScheduleAttemptStoreError>> {
        self.inner.unacknowledged(limit, after)
    }

    fn prune(&self, now: Timestamp) -> BoxFuture<'_, Result<u64, ScheduleAttemptStoreError>> {
        self.inner.prune(now)
    }
}

/// Central, which takes the next `takes` reports before the link is gone.
struct Link {
    takes: Arc<AtomicUsize>,
    heard: mpsc::UnboundedSender<ScheduleRunOutcome>,
}

impl OutboundDelivery for Link {
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        let taken = self
            .takes
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if taken {
            let _ = self.heard.send(outcome);
        }
        Box::pin(std::future::ready(taken))
    }
}

const LINK_UP: usize = 1_000;

/// One Mac's schedule driver with a disk, a link and a clock the test controls.
struct Mac {
    path: std::path::PathBuf,
    clock: Arc<ManualClock>,
    disk: Arc<UnsteadyDisk>,
    session: Arc<TurnUntilTold>,
    link_takes: Arc<AtomicUsize>,
    heard: mpsc::UnboundedReceiver<ScheduleRunOutcome>,
    calls: mpsc::UnboundedSender<ReceivedCall>,
    stop: watch::Sender<bool>,
    driver: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}

impl Mac {
    async fn running() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MACHINE_LOCAL_DATABASE);
        let clock = Arc::new(ManualClock::new(scheduled_start(1).due_at));
        let disk = Arc::new(UnsteadyDisk {
            inner: Mutex::new(ScheduleAttemptStore::open(&path).await.unwrap()),
            failing: 0.into(),
        });
        let session = Arc::new(TurnUntilTold::default());
        let link_takes = Arc::new(AtomicUsize::new(LINK_UP));
        let (calls, incoming) = mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(false);
        let (told, heard) = mpsc::unbounded_channel();
        let takes = link_takes.clone();
        let driver = tokio::spawn(run_schedule_calls_with_reporter(
            ChannelCalls(incoming),
            this_mac(),
            session.clone(),
            clock.clone(),
            disk.clone(),
            stopped,
            move |_, _| {
                Arc::new(Link {
                    takes: takes.clone(),
                    heard: told.clone(),
                }) as Arc<dyn OutboundDelivery>
            },
        ));
        Self {
            path,
            clock,
            disk,
            session,
            link_takes,
            heard,
            calls,
            stop,
            driver,
            _directory: directory,
        }
    }

    async fn offer(&self, start: &StartScheduleRun) -> StartScheduleRunAdmission {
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
    async fn settle(&self) {
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
    }

    async fn pass_seconds(&self, seconds: u64) {
        for _ in 0..seconds {
            self.settle().await;
            self.clock.advance(Duration::from_secs(1)).unwrap();
        }
        self.settle().await;
    }

    /// Stops the driver and says how many seconds that took on its clock.
    async fn stop(self) -> (std::path::PathBuf, tempfile::TempDir, u64) {
        self.stop.send_replace(true);
        let mut seconds = 0;
        loop {
            self.settle().await;
            if self.driver.is_finished() {
                break;
            }
            assert!(seconds < 60, "the stop must end by itself");
            self.clock.advance(Duration::from_secs(1)).unwrap();
            seconds += 1;
        }
        self.driver.await.unwrap();
        (self.path, self._directory, seconds)
    }
}

fn this_mac() -> ScheduleRunTarget {
    ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    }
}

fn accepted(start: &StartScheduleRun) -> ScheduleRunOutcome {
    ScheduleRunOutcome::TurnAccepted {
        accepted_at: start.due_at,
    }
}

/// A run that takes an hour at most, so no test reaches its own deadline.
fn hour_long(ordinal: u16) -> StartScheduleRun {
    StartScheduleRun {
        run_timeout_seconds: 3_600.try_into().unwrap(),
        ..scheduled_start(ordinal)
    }
}

/// What the next Router finds to report for `start`.
async fn saved(path: &std::path::Path, start: &StartScheduleRun) -> Vec<ScheduleRunOutcome> {
    ScheduleAttemptStore::open(path)
        .await
        .unwrap()
        .pending_for(&start.run_id, start.attempt)
        .await
        .unwrap()
        .map(|pending| pending.outcomes)
        .unwrap_or_default()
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
    // Arrange: the disk refuses the accepted turn for longer than the first tries, and Central
    // hears of it directly. Then the disk works again and the link is gone.
    let mut mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.failing.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(mac.offer(&start).await, StartScheduleRunAdmission::Accepted);
    mac.pass_seconds(5).await;
    assert_eq!(mac.heard.recv().await, Some(accepted(&start)));
    mac.settle().await;
    mac.link_takes.store(0, Ordering::SeqCst);
    mac.disk.failing.store(0, Ordering::SeqCst);

    // Act: the turn ends, and the Router stops.
    mac.session.finish.notify_one();
    mac.pass_seconds(5).await;
    let (path, _directory, _) = mac.stop().await;

    // Assert: the next Router still has the end to report.
    assert_eq!(
        saved(&path, &start).await,
        [accepted(&start), ScheduleRunOutcome::TurnFinished {}]
    );
}

#[tokio::test]
async fn an_end_central_did_not_take_is_saved_together_with_its_start() {
    // Arrange: a whole run while the disk refuses and the link is gone.
    let mut mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes.store(0, Ordering::SeqCst);
    mac.disk.failing.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(mac.offer(&start).await, StartScheduleRunAdmission::Accepted);
    mac.session.finish.notify_one();
    mac.pass_seconds(12).await;

    // Act: the link comes back for one report, then the disk works again and the Router stops.
    mac.link_takes.store(1, Ordering::SeqCst);
    mac.pass_seconds(6).await;
    assert_eq!(mac.heard.recv().await, Some(accepted(&start)));
    mac.disk.failing.store(0, Ordering::SeqCst);
    let (path, _directory, _) = mac.stop().await;

    // Assert
    assert_eq!(
        saved(&path, &start).await,
        [accepted(&start), ScheduleRunOutcome::TurnFinished {}]
    );
}

#[tokio::test]
async fn a_stop_waits_a_moment_for_the_disk_to_take_an_unsaved_end() {
    // Arrange: a finished turn whose end the disk refuses, with no link to Central.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes.store(0, Ordering::SeqCst);
    assert_eq!(mac.offer(&start).await, StartScheduleRunAdmission::Accepted);
    mac.settle().await;
    mac.disk.failing.store(3, Ordering::SeqCst);
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act: the disk takes writes again only after the stop has begun.
    let (path, _directory, _) = mac.stop().await;

    // Assert
    assert_eq!(
        saved(&path, &start).await,
        [accepted(&start), ScheduleRunOutcome::TurnFinished {}]
    );
}

#[tokio::test]
async fn a_stop_on_a_dead_disk_ends_within_five_seconds() {
    // Arrange
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes.store(0, Ordering::SeqCst);
    assert_eq!(mac.offer(&start).await, StartScheduleRunAdmission::Accepted);
    mac.settle().await;
    mac.disk.failing.store(usize::MAX, Ordering::SeqCst);
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act
    let (path, _directory, seconds) = mac.stop().await;

    // Assert: what was saved before stays, and the Router is not held up.
    assert!(seconds <= 5, "{seconds} seconds");
    assert_eq!(saved(&path, &start).await, [accepted(&start)]);
}
