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
