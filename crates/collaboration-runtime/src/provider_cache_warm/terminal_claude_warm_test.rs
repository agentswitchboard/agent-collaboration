use super::{
    Arc, BoxFuture, Duration, PolicyWarmCadence, TerminalClaudePeerPort,
    TerminalClaudeWarmCoordinator, TerminalKeepWarmPolicyPort, TerminalPeerSnapshot,
    TerminalPeerStatus, TerminalWarmPolicyLookup, TerminalWarmWriteOutcome,
    WARM_IN_FLIGHT_SETTLE_GRACE, WARM_PROMPT_TEXT,
};
use router_clock::ManualClock;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const SESSION: &str = "019f0000-0000-7000-8000-000000000001";
const WINDOW: Duration = Duration::from_secs(3 * 3600);
const EVERY: Duration = Duration::from_secs(240);
const SECOND: Duration = Duration::from_secs(1);

struct Terminal {
    health: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    peer: Mutex<Option<TerminalPeerSnapshot>>,
    enabled: AtomicBool,
    unavailable: AtomicBool,
    refuse_writes: AtomicBool,
    compaction: AtomicBool,
    probes: AtomicUsize,
    max_pings: u32,
    reads: AtomicUsize,
    writes: AtomicUsize,
}

impl TerminalClaudePeerPort for Terminal {
    fn last_activity_was_idle_compaction(&self, _: &str) -> BoxFuture<'_, bool> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(self.compaction.load(Ordering::SeqCst)))
    }
    fn live_interactive_cli_sessions(&self) -> BoxFuture<'_, Option<Vec<TerminalPeerSnapshot>>> {
        let peer = self.peer.lock().unwrap().clone();
        Box::pin(std::future::ready(Some(peer.into_iter().collect())))
    }

    fn write_warm_if_idle(
        &self,
        session_id: String,
        text: String,
    ) -> BoxFuture<'_, TerminalWarmWriteOutcome> {
        assert_eq!(session_id, SESSION);
        assert_eq!(text, WARM_PROMPT_TEXT);
        self.writes.fetch_add(1, Ordering::SeqCst);
        let outcome = if self.refuse_writes.load(Ordering::SeqCst) {
            TerminalWarmWriteOutcome::Busy
        } else {
            TerminalWarmWriteOutcome::Delivered
        };
        Box::pin(std::future::ready(outcome))
    }
}

impl TerminalKeepWarmPolicyPort for Terminal {
    fn owed_retry_wake(&self) -> Option<futures_util::stream::BoxStream<'static, ()>> {
        let mut signals = self.health.lock().unwrap().take()?;
        Some(Box::pin(futures_util::stream::poll_fn(move |cx| {
            signals.poll_recv(cx)
        })))
    }

    fn terminal_policy(&self, session_id: String) -> BoxFuture<'_, TerminalWarmPolicyLookup> {
        assert_eq!(session_id, SESSION);
        self.reads.fetch_add(1, Ordering::SeqCst);
        let cadence = PolicyWarmCadence {
            every: EVERY,
            max_pings: self.max_pings,
        };
        Box::pin(std::future::ready(
            if self.unavailable.load(Ordering::SeqCst) {
                TerminalWarmPolicyLookup::Unavailable
            } else {
                TerminalWarmPolicyLookup::Resolved(
                    self.enabled.load(Ordering::SeqCst).then_some(cadence),
                )
            },
        ))
    }
}

struct Fixture {
    terminal: Arc<Terminal>,
    clock: Arc<ManualClock>,
    coordinator: TerminalClaudeWarmCoordinator,
}

impl Fixture {
    async fn start(enabled: bool) -> Self {
        Self::with_budget(enabled, 44).await
    }
    async fn with_budget(enabled: bool, max_pings: u32) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let terminal = Arc::new(Terminal {
            health: Mutex::default(),
            peer: Mutex::new(Some(TerminalPeerSnapshot {
                session_id: SESSION.to_owned(),
                started_at: 0,
                status: TerminalPeerStatus::Idle,
                status_updated_at: Some(0),
            })),
            enabled: AtomicBool::new(enabled),
            unavailable: AtomicBool::new(false),
            refuse_writes: AtomicBool::new(false),
            compaction: AtomicBool::new(false),
            probes: AtomicUsize::new(0),
            max_pings,
            reads: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
        });
        let mut coordinator =
            TerminalClaudeWarmCoordinator::new(terminal.clone(), terminal.clone(), clock.clone());
        coordinator.scan().await;
        Self {
            terminal,
            clock,
            coordinator,
        }
    }

    async fn poll(&mut self, delay: Duration, status: TerminalPeerStatus, updated: i64) {
        self.clock.advance(delay).unwrap();
        {
            let mut peer = self.terminal.peer.lock().unwrap();
            let snapshot = peer.as_mut().unwrap();
            snapshot.status = status;
            snapshot.status_updated_at = Some(updated);
        }
        self.coordinator.scan().await;
    }

    fn in_flight(&self) -> bool {
        self.coordinator.sessions[SESSION].warm_in_flight.is_some()
    }

    fn writes(&self) -> usize {
        self.terminal.writes.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn fast_and_observed_warms_preserve_the_window_and_real_completion_restarts_it() {
    use TerminalPeerStatus::{Busy, Idle};
    for fast in [true, false] {
        let mut fixture = Fixture::start(true).await;
        let mut elapsed = Duration::ZERO;
        let mut writes = 0usize;
        // Warm on time until the 3h keep-warm window from the initial idle end expires;
        // fast and observed warm completions must NOT extend that window.
        while elapsed + EVERY < WINDOW {
            fixture
                .poll(EVERY, Idle, elapsed.as_secs().cast_signed())
                .await;
            elapsed += EVERY;
            writes += 1;
            assert_eq!(fixture.writes(), writes);
            assert!(fixture.in_flight());
            if fast {
                fixture
                    .poll(SECOND, Idle, (elapsed + SECOND).as_secs().cast_signed())
                    .await;
                elapsed += SECOND;
            } else {
                fixture
                    .poll(SECOND, Busy, elapsed.as_secs().cast_signed())
                    .await;
                elapsed += SECOND;
                assert!(fixture.in_flight());
                fixture
                    .poll(Duration::ZERO, Idle, elapsed.as_secs().cast_signed())
                    .await;
            }
            assert!(!fixture.in_flight());
        }

        // Poll AT the next armed deadline (elapsed + EVERY > WINDOW): the deadline is
        // on time (0s late), so only the original 3h keep-warm window from last_real_end
        // suppresses it. If warm turns had extended the window, this poll would write.
        fixture
            .poll(EVERY, Idle, (elapsed + EVERY).as_secs().cast_signed())
            .await;
        elapsed += EVERY;
        assert!(elapsed >= WINDOW);
        assert_eq!(fixture.writes(), writes);

        // A real Busy -> Idle turn restarts the window and warms on time after EVERY.
        fixture
            .poll(SECOND, Busy, (elapsed + SECOND).as_secs().cast_signed())
            .await;
        elapsed += SECOND;
        fixture
            .poll(SECOND, Idle, (elapsed + SECOND).as_secs().cast_signed())
            .await;
        elapsed += SECOND;
        fixture
            .poll(EVERY, Idle, elapsed.as_secs().cast_signed())
            .await;
        assert_eq!(fixture.writes(), writes + 1);
    }
}

#[tokio::test]
async fn missed_warm_after_sleep_or_reenable_sends_no_writes() {
    use TerminalPeerStatus::{Busy, Idle};

    // 1. Sleep jump well past EVERY + 30s drops the missed ping (0 writes),
    //    and a real Busy -> Idle turn afterwards resumes warming on time.
    let mut sleeping = Fixture::start(true).await;
    sleeping.poll(Duration::from_secs(10_000), Idle, 0).await;
    assert_eq!(sleeping.writes(), 0);
    assert!(!sleeping.in_flight());
    sleeping.poll(SECOND, Busy, 10_001).await;
    sleeping.poll(SECOND, Idle, 10_002).await;
    sleeping.poll(EVERY, Idle, 10_002).await;
    assert_eq!(sleeping.writes(), 1);

    // 2. Re-enabling after sitting disabled past EVERY + 30s drops the missed ping (0 writes).
    let mut reenabled = Fixture::start(false).await;
    reenabled.poll(EVERY, Idle, 0).await;
    assert_eq!(reenabled.writes(), 0);
    reenabled.terminal.enabled.store(true, Ordering::SeqCst);
    reenabled.poll(Duration::from_secs(60), Idle, 0).await;
    reenabled.coordinator.invalidate_policy();
    reenabled.poll(Duration::ZERO, Idle, 0).await;
    assert_eq!(reenabled.terminal.reads.load(Ordering::SeqCst), 2);
    assert_eq!(reenabled.writes(), 0);

    // 3. Real macOS sleep: monotonic advances 239s, UTC jumps +2h while monotonic pauses,
    //    then 1s later monotonic hits EVERY (240s) with 0s mono lateness -> 0 writes.
    use router_clock::ClockNow;
    let mut mac_sleep = Fixture::start(true).await;
    mac_sleep.poll(EVERY - SECOND, Idle, 0).await;
    assert_eq!(mac_sleep.writes(), 0);
    mac_sleep
        .clock
        .set_utc(mac_sleep.clock.utc_now() + chrono::Duration::hours(2));
    mac_sleep.poll(SECOND, Idle, 0).await;
    assert_eq!(mac_sleep.writes(), 0);
    assert!(!mac_sleep.in_flight());

    // 4. Setting change after real macOS sleep (mono = 60s, UTC jumped +2h) -> 0 writes.
    let mut sleep_refresh = Fixture::start(false).await;
    sleep_refresh.poll(Duration::from_secs(60), Idle, 0).await;
    sleep_refresh
        .clock
        .set_utc(sleep_refresh.clock.utc_now() + chrono::Duration::hours(2));
    sleep_refresh.terminal.enabled.store(true, Ordering::SeqCst);
    sleep_refresh.coordinator.invalidate_policy();
    sleep_refresh.poll(Duration::ZERO, Idle, 0).await;
    sleep_refresh.poll(EVERY, Idle, 0).await;
    assert_eq!(sleep_refresh.writes(), 0);

    // 5. Backward NTP jump (-1h UTC) does not break an on-time terminal warm write.
    let mut ntp = Fixture::start(true).await;
    ntp.poll(EVERY - SECOND, Idle, 0).await;
    ntp.clock
        .set_utc(ntp.clock.utc_now() - chrono::Duration::hours(1));
    ntp.poll(SECOND, Idle, 0).await;
    assert_eq!(ntp.writes(), 1);

    // 6. A refused/busy write disarms without scheduling a dead full-cadence retry (N1).
    let mut refused = Fixture::start(true).await;
    refused.terminal.refuse_writes.store(true, Ordering::SeqCst);
    refused.poll(EVERY, Idle, 0).await;
    assert_eq!(refused.writes(), 1);
    assert!(refused.coordinator.sessions[SESSION].next.is_none());
    refused
        .terminal
        .refuse_writes
        .store(false, Ordering::SeqCst);
    refused.poll(EVERY, Idle, 0).await;
    assert_eq!(refused.writes(), 1, "no retry timer after refused write");
}

#[tokio::test]
async fn unobserved_terminal_write_stops_at_grace_without_a_record() {
    let (events, _guard) = super::super::ping_capture::PingCapture::install();
    use TerminalPeerStatus::Idle;
    let mut fixture = Fixture::start(true).await;
    fixture.poll(EVERY, Idle, 240).await;
    fixture
        .poll(WARM_IN_FLIGHT_SETTLE_GRACE - SECOND, Idle, 240)
        .await;
    assert!(fixture.in_flight());
    fixture.poll(SECOND, Idle, 240).await;
    assert!(!fixture.in_flight());
    fixture.poll(EVERY, Idle, 240).await;
    assert_eq!(
        fixture.writes(),
        1,
        "no follow-up after an unobserved write"
    );
    assert!(events.take().is_empty());
    assert_eq!(fixture.terminal.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn disabled_policy_busy_and_disconnected_terminals_do_not_receive_writes() {
    use TerminalPeerStatus::{Busy, Idle};
    let mut fixture = Fixture::start(false).await;
    fixture.poll(Duration::from_secs(120), Idle, 0).await;
    assert_eq!(fixture.writes(), 0);
    assert_eq!(fixture.coordinator.sessions[SESSION].cached, Some(None));
    fixture.terminal.enabled.store(true, Ordering::SeqCst);
    fixture.poll(Duration::from_secs(60), Idle, 0).await;
    assert_eq!(fixture.terminal.reads.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.writes(), 0);
    fixture.coordinator.invalidate_policy();
    fixture.poll(Duration::ZERO, Idle, 0).await;
    assert_eq!(fixture.terminal.reads.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.writes(), 0);
    fixture.poll(Duration::from_secs(60), Idle, 0).await;
    assert_eq!(fixture.writes(), 1);
    fixture.poll(SECOND, Busy, 241).await;
    fixture.poll(EVERY, Busy, 241).await;
    assert!(fixture.in_flight());
    fixture.poll(SECOND, Idle, 482).await;
    fixture.poll(EVERY, Busy, 722).await;
    assert_eq!(fixture.writes(), 1);
    *fixture.terminal.peer.lock().unwrap() = None;
    fixture.coordinator.scan().await;
    assert!(fixture.coordinator.sessions.is_empty());
}

#[tokio::test]
async fn terminal_lookup_parks_after_three_failures_and_warms_on_admission() {
    let mut fixture = Fixture::start(false).await;
    fixture.terminal.unavailable.store(true, Ordering::SeqCst);
    fixture.coordinator.invalidate_policy();
    let baseline = fixture.terminal.reads.load(Ordering::SeqCst);
    for (seconds, reads) in [(0, 1), (4, 1), (1, 2), (29, 2), (1, 3), (180, 3)] {
        fixture
            .poll(Duration::from_secs(seconds), TerminalPeerStatus::Idle, 0)
            .await;
        assert_eq!(
            fixture.terminal.reads.load(Ordering::SeqCst),
            baseline + reads
        );
        assert!(fixture.coordinator.sessions[SESSION].cached.is_none());
        assert_eq!(fixture.writes(), 0);
    }
    fixture.terminal.unavailable.store(false, Ordering::SeqCst);
    fixture.terminal.enabled.store(true, Ordering::SeqCst);
    fixture.coordinator.invalidate_policy();
    fixture
        .poll(Duration::ZERO, TerminalPeerStatus::Idle, 0)
        .await;
    assert_eq!(fixture.terminal.reads.load(Ordering::SeqCst), baseline + 4);
    assert_eq!(fixture.writes(), 0);
    fixture
        .poll(Duration::from_secs(25), TerminalPeerStatus::Idle, 0)
        .await;
    assert_eq!(fixture.writes(), 1);
}

#[tokio::test]
async fn terminal_owed_work_releases_its_wake_on_resolution_or_disconnect() {
    use futures_util::FutureExt as _;
    for disconnect in [false, true] {
        let Fixture {
            terminal,
            clock,
            mut coordinator,
        } = Fixture::start(false).await;
        let (health, signals) = tokio::sync::mpsc::unbounded_channel();
        *terminal.health.lock().unwrap() = Some(signals);
        terminal.unavailable.store(true, Ordering::SeqCst);
        coordinator.invalidate_policy();
        let before = terminal.reads.load(Ordering::SeqCst);
        let stop = tokio_util::sync::CancellationToken::new();
        let mut run = Box::pin(coordinator.run(stop.clone()));
        for seconds in [0, 5, 30, 60] {
            clock.advance(Duration::from_secs(seconds)).unwrap();
            assert!(run.as_mut().now_or_never().is_none());
        }
        assert_eq!(terminal.reads.load(Ordering::SeqCst), before + 3);
        terminal.unavailable.store(false, Ordering::SeqCst);
        if disconnect {
            *terminal.peer.lock().unwrap() = None;
            clock.advance(SECOND).unwrap();
        } else {
            health.send(()).unwrap();
        }
        assert!(run.as_mut().now_or_never().is_none());
        assert!(health.is_closed());
        assert_eq!(
            terminal.reads.load(Ordering::SeqCst),
            before + 3 + usize::from(!disconnect)
        );
        stop.cancel();
        run.await.unwrap();
    }
}

#[tokio::test]
async fn terminal_records_one_unknown_only_for_observed_completion() {
    use TerminalPeerStatus::{Busy, Idle};
    let (events, _guard) = super::super::ping_capture::PingCapture::install();
    for fast in [true, false] {
        let mut fixture = Fixture::start(true).await;
        fixture.poll(EVERY, Idle, 0).await;
        assert!(fixture.in_flight());
        assert!(events.take().is_empty());
        if !fast {
            fixture.poll(SECOND, Busy, 240).await;
        }
        fixture.poll(SECOND, Idle, 241).await;
        fixture.poll(SECOND, Idle, 241).await;
        assert_eq!(events.take(), ["unknown"]);
        assert_eq!(fixture.terminal.probes.load(Ordering::SeqCst), 0);
        fixture.terminal.refuse_writes.store(true, Ordering::SeqCst);
        fixture.poll(EVERY - SECOND, Idle, 241).await;
        assert_eq!(fixture.writes(), 2);
        assert!(!fixture.in_flight());
        assert!(events.take().is_empty());
    }
}

#[tokio::test]
async fn idle_compaction_does_not_renew_an_exhausted_terminal_budget() {
    use TerminalPeerStatus::{Busy, Idle};
    let mut fixture = Fixture::with_budget(true, 3).await;
    for index in 1..=3 {
        fixture.poll(EVERY, Idle, 0).await;
        assert!(fixture.in_flight());
        fixture.poll(SECOND, Busy, 0).await;
        fixture.poll(SECOND, Idle, index * 242).await;
    }
    fixture.poll(EVERY, Idle, 726).await;
    assert_eq!(fixture.writes(), 3);
    assert_eq!(fixture.terminal.probes.load(Ordering::SeqCst), 0);
    for (compaction, expected, probes) in [(true, 3, 1), (false, 4, 2)] {
        fixture
            .terminal
            .compaction
            .store(compaction, Ordering::SeqCst);
        fixture.poll(SECOND, Busy, 0).await;
        fixture.poll(SECOND, Idle, 0).await;
        fixture.poll(EVERY, Idle, 0).await;
        assert_eq!(fixture.writes(), expected);
        assert_eq!(fixture.terminal.probes.load(Ordering::SeqCst), probes);
    }
}
