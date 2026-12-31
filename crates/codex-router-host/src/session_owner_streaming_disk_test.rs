//! The test task drives one ManualClock. The SQLite worker reports the actual
//! commit boundary, and only the writer's own sleeps request clock advances.
use super::*;
use router_clock::ClockInstant;
use router_clock::ClockNow as _;
use runtime_primitives::{Clock, SyncTime};
use std::pin::Pin;
use switchboard_session_log::{SessionLogFaultPoint, SessionLogStore};
use tokio::sync::watch;

type Release = std::sync::mpsc::Sender<()>;

struct WriterClock {
    clock: Arc<ManualClock>,
    deadlines: mpsc::UnboundedSender<(ClockInstant, CancellationToken)>,
}

impl Clock for WriterClock {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl router_clock::ClockNow for WriterClock {
    fn utc_now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }
}

impl RuntimeClock for WriterClock {
    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let sleep = self.clock.sleep_until(deadline);
        Box::pin(async move {
            let active = CancellationToken::new();
            let _done = active.clone().drop_guard();
            let _sent = self.deadlines.send((deadline, active));
            sleep.await;
        })
    }
}

pub(super) struct SlowDisk {
    pub(super) clock: Arc<ManualClock>,
    pub(super) lose: Arc<AtomicBool>,
    pub(super) commits: watch::Sender<()>,
    deadlines: mpsc::UnboundedReceiver<(ClockInstant, CancellationToken)>,
    hold: Arc<Mutex<Option<oneshot::Sender<Release>>>>,
}

impl SlowDisk {
    pub(super) async fn open(
        clock: Arc<ManualClock>,
        path: &std::path::Path,
        pauses: mpsc::UnboundedSender<Release>,
    ) -> (
        Self,
        Arc<SessionLogWriter>,
        switchboard_session_events::SessionLogWriterTask,
    ) {
        let (send, deadlines) = mpsc::unbounded_channel();
        let writer_clock = Arc::new(WriterClock {
            clock: clock.clone(),
            deadlines: send,
        });
        let disk = Self {
            clock,
            lose: Arc::default(),
            hold: Arc::default(),
            commits: watch::channel(()).0,
            deadlines,
        };
        let hold = disk.hold.clone();
        let committed = disk.commits.clone();
        let draft_in_group = AtomicBool::new(false);
        let store = SessionLogStore::open(path)
            .await
            .unwrap()
            .with_lost_answer_for_test(disk.lose.clone())
            .with_probe(Box::new(move |point| match point {
                SessionLogFaultPoint::GroupBegun => draft_in_group.store(false, Ordering::Relaxed),
                SessionLogFaultPoint::DraftSaved => draft_in_group.store(true, Ordering::Relaxed),
                SessionLogFaultPoint::BeforeCommit => {
                    // Only the isolated writer thread blocks. Dropping either
                    // release on test failure must also let the writer exit.
                    if draft_in_group.load(Ordering::Relaxed) {
                        let gate = hold.lock().unwrap().take();
                        if let Some(entered) = gate {
                            let (release, wait) = std::sync::mpsc::channel();
                            if entered.send(release).is_ok() {
                                let _released = wait.recv();
                            }
                        }
                    }
                    let (resume, paused) = std::sync::mpsc::channel();
                    if pauses.send(resume).is_ok() {
                        let _resumed = paused.recv();
                    }
                }
                SessionLogFaultPoint::AfterCommit => committed.send_replace(()),
                _ => {}
            }));
        let (log, task) = SessionLogWriter::with_store(store, writer_clock, Default::default());
        (disk, log, task)
    }

    pub(super) fn hold_next_draft(&self) -> oneshot::Receiver<Release> {
        let (entered, blocked) = oneshot::channel();
        assert!(self.hold.lock().unwrap().replace(entered).is_none());
        blocked
    }

    // Keep the goal pinned while following deadlines. A cancelled wait or a
    // deadline already passed during a stall cannot move the clock again.
    pub(super) async fn drive<T>(&mut self, goal: impl Future<Output = T>) -> T {
        tokio::pin!(goal);
        loop {
            tokio::select! {
                biased;
                result = &mut goal => return result,
                Some((deadline, done)) = self.deadlines.recv() => {
                    let remaining = deadline.saturating_duration_since(self.clock.monotonic_now());
                    if !done.is_cancelled() && !remaining.is_zero() {
                        self.clock.advance(remaining).unwrap();
                    }
                }
            }
        }
    }
}

pub(super) async fn run_with_stalls<T>(
    clock: &ManualClock,
    stall: Duration,
    mut pauses: mpsc::UnboundedReceiver<Release>,
    scenario: impl Future<Output = T>,
) -> T {
    tokio::pin!(scenario);
    loop {
        tokio::select! {
            result = &mut scenario => return result,
            Some(resume) = pauses.recv() => {
                clock.advance(stall).unwrap();
                resume.send(()).unwrap();
            }
        }
    }
}
