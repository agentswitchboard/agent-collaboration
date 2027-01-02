//! V29: standalone and managed cache-warm runtime behavior on one injected manual clock.
use super::{
    Arc, AtomicBool, BTreeMap, CLAUDE_DEFAULT_POLICY_CADENCE, CancellationToken, Duration,
    EndpointRef, InputId, JoinHandle, PolicyWarmCadence, ProviderCacheWarmRuntime,
    ProviderSettingKind, ResolvedSessionWarmPolicy, SessionEvent, SessionRef, SessionState,
    SessionWarmCell, SettingEvidence, SettingValueId, StdMutex, WarmCadence, WarmChangeNotice,
    WarmChangeScope, WarmHarness, WarmModelFence, WarmPolicyLookup, WarmPolicyResolveFuture,
    WarmPolicyResolver, WarmPromptFuture, WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun,
    WarmSessionScope, lock,
};
use central_engine_test_support::reach::ReachTracker;
use collaboration_protocol::EndpointId;
use hegel::generators as gs;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{ConnectionEpoch, ObservedSetting, OwnerAddress, OwnerIncarnation},
};
use router_clock::ManualClock;
use session_event_model::{StopReason, TurnOutcome};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{mpsc, oneshot};

const MINUTES_55: Duration = Duration::from_secs(55 * 60);

struct RecordingSubmitter {
    attempts: AtomicUsize,
    refusals_left: AtomicUsize,
    sent: mpsc::UnboundedSender<(SessionRef, WarmRun, InputId)>,
}

impl WarmPromptSubmitter for RecordingSubmitter {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        _previous_pings: u32,
        input_id: InputId,
        fence: CancellationToken,
        _model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        let refused = fence.is_cancelled()
            || self
                .refusals_left
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok();
        Box::pin(async move {
            if refused || fence.is_cancelled() {
                return Err(WarmPromptRefusalReason::SessionBusy);
            }
            let _ = self.sent.send((target, run, input_id));
            Ok(())
        })
    }
}

struct Harness {
    clock: Arc<ManualClock>,
    submitter: Arc<RecordingSubmitter>,
    sent: mpsc::UnboundedReceiver<(SessionRef, WarmRun, InputId)>,
    warm: Arc<ProviderCacheWarmRuntime>,
}

fn endpoint() -> EndpointRef {
    EndpointRef {
        service_id: "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89"
            .to_owned()
            .try_into()
            .unwrap_or_else(|error| panic!("service ID: {error:?}")),
        endpoint_id: EndpointId::try_from("claude-local".to_owned())
            .unwrap_or_else(|error| panic!("endpoint ID: {error:?}")),
    }
}

fn cadence(every_minutes: u64, for_hours: u64) -> PolicyWarmCadence {
    PolicyWarmCadence {
        every: Duration::from_secs(every_minutes * 60),
        max_pings: u32::try_from(((for_hours * 60 - 1) / every_minutes).max(1)).unwrap(),
    }
}

fn harness_with(refusals: usize) -> Harness {
    let clock = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z"
            .parse()
            .unwrap_or_else(|error| panic!("start time: {error:?}")),
    ));
    let (sender, receiver) = mpsc::unbounded_channel();
    let submitter = Arc::new(RecordingSubmitter {
        attempts: AtomicUsize::new(0),
        refusals_left: AtomicUsize::new(refusals),
        sent: sender,
    });
    let warm = ProviderCacheWarmRuntime::for_standalone(
        WarmHarness::Claude,
        WarmCadence {
            every: MINUTES_55,
            max_pings: 8,
        },
        endpoint(),
        clock.clone(),
        submitter.clone(),
        Arc::default(),
    );
    Harness {
        clock,
        submitter,
        sent: receiver,
        warm,
    }
}

fn harness() -> Harness {
    harness_with(0)
}

fn fixture_run() -> WarmRun {
    ordered_run((1, 0))
}

type RunOrder = (u64, u64);

fn ordered_run((owner_seq, generation): RunOrder) -> WarmRun {
    let fixture_id =
        uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0000 + u128::from(owner_seq));
    WarmRun {
        owner_seq,
        owner: OwnerAddress {
            incarnation: OwnerIncarnation(fixture_id),
            connection_epoch: ConnectionEpoch(fixture_id),
        },
        generation: SessionGeneration::from_number(generation),
    }
}

impl Harness {
    fn attempts(&self) -> usize {
        self.submitter.attempts.load(Ordering::SeqCst)
    }

    async fn settle(&self) {
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
    }

    async fn advance(&self, by: Duration) {
        self.clock
            .advance(by)
            .unwrap_or_else(|error| panic!("manual clock advance: {error:?}"));
        self.settle().await;
    }

    fn observe(&self, session: &str, event: SessionEvent) {
        self.warm.observe_live_event(session, fixture_run(), &event);
    }

    fn start_turn(&self, session: &str, turn: &str, input: &InputId) {
        self.observe(
            session,
            SessionEvent::TurnStarted {
                turn_id: turn.to_owned(),
                input_id: input.clone(),
            },
        );
    }

    fn end_turn(&self, session: &str, turn: &str) {
        self.observe(
            session,
            SessionEvent::TurnEnded {
                turn_id: turn.to_owned(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            },
        );
    }

    fn real_turn(&self, session: &str, turn: &str) {
        let input = InputId::new(format!("real-input-{turn}"))
            .unwrap_or_else(|error| panic!("input ID: {error:?}"));
        self.start_turn(session, turn, &input);
        self.end_turn(session, turn);
    }

    fn warm_turn(&self, session: &str, turn: &str, input: &InputId) {
        self.start_turn(session, turn, input);
        self.end_turn(session, turn);
    }

    fn next_sent(&mut self) -> Option<(SessionRef, InputId)> {
        self.sent
            .try_recv()
            .ok()
            .map(|(target, _, input)| (target, input))
    }
}

#[tokio::test]
async fn idle_session_gets_one_warm_prompt() {
    let mut harness = harness();
    harness.real_turn("session-one", "turn-1");

    harness.advance(Duration::from_secs(54 * 60)).await;
    assert!(harness.next_sent().is_none(), "54 minutes is too early");

    harness.advance(Duration::from_secs(60)).await;
    let (target, _) = harness.next_sent().expect("55 minutes sends one prompt");
    assert_eq!(String::from(target.session_id.clone()), "session-one");
    assert_eq!(target.endpoint, endpoint());

    harness.advance(Duration::from_secs(60)).await;
    assert!(
        harness.next_sent().is_none(),
        "one prompt, not one per minute"
    );
    assert_eq!(harness.attempts(), 1);
}

#[tokio::test]
async fn busy_session_gets_none() {
    let mut harness = harness_with(1);
    harness.real_turn("session-one", "turn-1");

    harness.advance(MINUTES_55).await;
    assert_eq!(harness.attempts(), 1);
    assert!(harness.next_sent().is_none(), "a refusal sends nothing");

    harness.advance(MINUTES_55 * 3).await;
    assert_eq!(harness.attempts(), 1, "no retry timer after a refusal");

    harness.real_turn("session-one", "turn-2");
    harness.advance(MINUTES_55).await;
    assert!(harness.next_sent().is_some());
}

#[tokio::test]
async fn running_turn_disarms_the_timer() {
    let mut harness = harness();
    harness.real_turn("session-one", "turn-1");
    harness.advance(Duration::from_secs(30 * 60)).await;

    let input = InputId::new("real-input-2").expect("input ID");
    harness.start_turn("session-one", "turn-2", &input);
    harness.advance(MINUTES_55 * 2).await;
    assert_eq!(harness.attempts(), 0, "no prompt while a turn runs");

    harness.end_turn("session-one", "turn-2");
    harness.advance(MINUTES_55).await;
    assert!(harness.next_sent().is_some());
}

#[tokio::test]
async fn warm_turns_do_not_extend_the_limit() {
    let mut harness = harness();
    harness.real_turn("session-one", "turn-1");

    for round in 1..=8 {
        harness.advance(MINUTES_55).await;
        let (_, input_id) = harness
            .next_sent()
            .unwrap_or_else(|| panic!("warm prompt {round} is due inside 8 hours"));
        harness.warm_turn("session-one", &format!("warm-{round}"), &input_id);
    }

    harness.advance(MINUTES_55).await;
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 8);
}

#[tokio::test]
async fn real_input_steered_into_a_warm_turn_counts_as_real_work() {
    let mut harness = harness();
    harness.real_turn("session-one", "turn-1");
    harness.advance(MINUTES_55).await;
    let (_, warm_input) = harness.next_sent().expect("first warm prompt");
    harness.start_turn("session-one", "warm-1", &warm_input);
    harness.observe(
        "session-one",
        SessionEvent::InputAccepted {
            input_id: InputId::new("steered-real").expect("input ID"),
            turn_id: "warm-1".to_owned(),
        },
    );
    harness.advance(Duration::from_secs(7 * 3600)).await;
    harness.end_turn("session-one", "warm-1");

    harness.advance(MINUTES_55).await;
    assert!(harness.next_sent().is_some());
}

#[tokio::test]
async fn close_archive_and_unload_drop_only_the_inactive_sessions_timer() {
    let mut harness = harness();
    harness.real_turn("session-two", "turn-1");

    for (session, state) in [
        ("session-one", SessionState::Closed),
        ("session-three", SessionState::Archived),
        ("session-four", SessionState::Unloaded),
    ] {
        harness.real_turn(session, "turn-1");
        harness.observe(session, SessionEvent::StateChanged { state });
        harness.end_turn(session, "late-end");
    }
    harness.advance(MINUTES_55).await;

    let (target, _) = harness.next_sent().expect("the open session is warmed");
    assert_eq!(String::from(target.session_id), "session-two");
    assert!(
        harness.next_sent().is_none(),
        "only the open session is warmed"
    );
    assert_eq!(harness.attempts(), 1);
}

#[tokio::test]
async fn shutdown_stops_every_timer_before_anything_can_submit() {
    let harness = harness();
    harness.real_turn("session-one", "turn-1");

    harness.warm.shutdown().await;
    harness.advance(MINUTES_55 * 2).await;
    harness.real_turn("session-one", "turn-2");
    harness.advance(MINUTES_55).await;

    assert_eq!(harness.attempts(), 0);
}

#[path = "provider_cache_warm_run_test.rs"]
mod ordered_runs;

#[path = "provider_cache_warm_managed_test.rs"]
mod managed_tests;

#[tokio::test]
async fn runtime_records_only_completed_warm_turns() {
    use super::{TurnTokenUsage, ping_capture::PingCapture};
    let (events, _guard) = PingCapture::install();
    for (read, expected) in [(Some(100), "hit"), (Some(0), "miss"), (None, "unknown")] {
        let mut h = harness();
        h.real_turn("session", "real");
        h.advance(MINUTES_55).await;
        let (_, input) = h.next_sent().expect("one ping");
        h.start_turn("session", "ping", &input);
        assert!(events.take().is_empty());
        let usage = read.map(|cached| TurnTokenUsage {
            cached_read_tokens: Some(cached),
            input_tokens: Some(10),
            ..Default::default()
        });
        h.warm.observe_turn_end("session", fixture_run(), usage);
        h.warm.observe_turn_end("session", fixture_run(), usage);
        assert_eq!(events.take(), [expected]);
        h.warm.shutdown().await;
    }
    let mut refused = harness_with(1);
    refused.real_turn("session", "real");
    refused.advance(MINUTES_55).await;
    assert_eq!(refused.attempts(), 1);
    assert!(refused.next_sent().is_none());
    assert!(events.take().is_empty());
    refused.warm.shutdown().await;
    let mut h = harness();
    h.real_turn("session", "real");
    h.advance(MINUTES_55).await;
    let (_, input) = h.next_sent().unwrap();
    h.start_turn("session", "ping", &input);
    h.observe(
        "session",
        SessionEvent::InputAccepted {
            input_id: InputId::new("human").unwrap(),
            turn_id: "ping".into(),
        },
    );
    h.end_turn("session", "ping");
    assert!(events.take().is_empty());
    h.warm.shutdown().await;
}

struct RestoredSubmitter {
    saved: switchboard_session_store::WarmProgress,
    sends: Arc<RecordingSubmitter>,
}
impl super::WarmHistory for RestoredSubmitter {
    fn last_end<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Option<switchboard_session_store::WarmProgress>> {
        Box::pin(std::future::ready(Some(self.saved)))
    }
    fn record_end<'a>(
        &'a self,
        _: &'a SessionRef,
        _: i64,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        panic!("restoring history must not record a real turn")
    }
    fn finish_ping<'a>(
        &'a self,
        _: &'a SessionRef,
        _: &'a InputId,
        progress: switchboard_session_store::WarmProgress,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        assert_eq!(progress.pings_sent, 2);
        Box::pin(std::future::ready(()))
    }
}
impl WarmPromptSubmitter for RestoredSubmitter {
    fn history(&self) -> Option<&dyn super::WarmHistory> {
        Some(self)
    }
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        previous: u32,
        input: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        self.sends
            .submit_warm_prompt(target, run, previous, input, fence, model)
    }
}

#[tokio::test]
async fn runtime_restores_last_ping_end_count_and_stop_independently() {
    use router_clock::ClockNow;
    use switchboard_session_store::{WarmProgress, WarmStop};
    for stopped in [
        None,
        Some(WarmStop::PingBudgetExhausted),
        Some(WarmStop::CacheMissed),
    ] {
        let mut h = harness();
        let now = h.clock.utc_now().timestamp_millis();
        let saved = WarmProgress {
            last_real_end_ms: now - 56 * 60000,
            last_turn_end_ms: now - 60000,
            pings_sent: 1,
            stopped,
        };
        let submitter = Arc::new(RestoredSubmitter {
            saved,
            sends: h.submitter.clone(),
        });
        h.warm = ProviderCacheWarmRuntime::for_standalone(
            WarmHarness::Claude,
            WarmCadence {
                every: MINUTES_55,
                max_pings: 2,
            },
            endpoint(),
            h.clock.clone(),
            submitter,
            Arc::default(),
        );
        h.warm
            .observe_session_settings("restored", fixture_run(), &BTreeMap::new());
        h.settle().await;
        let due = h.clock.monotonic_now().after(Duration::from_secs(54 * 60));
        assert_eq!(
            h.clock.has_not_due_check_now(due),
            stopped.is_none(),
            "restored timer for {stopped:?}"
        );
        h.advance(Duration::from_secs(54 * 60 - 1)).await;
        assert_eq!(h.attempts(), 0);
        h.advance(Duration::from_secs(1)).await;
        if stopped.is_none() {
            let (_, input) = h
                .next_sent()
                .expect("ping due exactly 55 minutes after the saved ping end");
            h.warm_turn("restored", "second", &input);
        }
        h.advance(MINUTES_55).await;
        assert_eq!(
            h.attempts(),
            usize::from(stopped.is_none()),
            "restored stop: {stopped:?}"
        );
        h.warm.shutdown().await;
    }
}
