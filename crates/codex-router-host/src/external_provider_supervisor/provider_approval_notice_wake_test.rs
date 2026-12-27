//! Deterministic unit tests for `provider_approval_notice_wake.rs` on an injected `ManualClock`:
//! - Proof #5: backoff (`15s, 30s, ...`), new notice wakes at once, 1-hour expiry logs once and
//!   stops retrying.
//! - Proof #4: closed/archived/unreadable saved states, live-elsewhere partial settlement &
//!   reload after terminal closes.
//! - Proof #6: Host shutdown during an in-flight load and during a retry wait drains
//!   `operation_tasks` and lets `Arc::try_unwrap(store)` succeed.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex as StdMutex, OnceLock, Weak},
    time::Duration,
};

use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use router_clock::{ManualClock, RuntimeClock};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalRequestId, CentralSessionId,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::{Mutex, Notify, watch};
use tracing_subscriber::{Layer, layer::SubscriberExt};

use super::{
    ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort, WakeSavedStateCheck,
    WakeSessionLoad,
};
use crate::{ExternalProviderSupervisor, approval_notice_book::NoticeBook};

const SERVICE: &str = "019c0000-0000-7000-8000-00000000aa01";
const MACHINE: &str = "019c0000-0000-7000-8000-00000000aa02";
const ORG: &str = "019c0000-0000-7000-8000-00000000aa03";
const ENROLLMENT: &str = "019c0000-0000-7000-8000-00000000aa04";
const WORKSPACE: &str = "019c0000-0000-7000-8000-00000000aa05";
const CENTRAL_SESSION: &str = "019c0000-0000-7000-8000-00000000aa06";

fn req(index: u32) -> ApprovalRequestId {
    format!("019f0000-0000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

fn central_session() -> CentralSessionId {
    CENTRAL_SESSION.parse().unwrap()
}

struct ScriptedWakePort {
    saved_states: StdMutex<VecDeque<WakeSavedStateCheck>>,
    default_saved: StdMutex<WakeSavedStateCheck>,
    loads: StdMutex<VecDeque<WakeSessionLoad>>,
    default_load: StdMutex<WakeSessionLoad>,
    load_calls: watch::Sender<usize>,
    hold_load: StdMutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    /// Keeps an upgraded `Arc` alive only inside `load_session`, mirroring `CompositeWakeBridge`.
    store: Weak<Mutex<ProviderOperationStore>>,
    tier_answers: StdMutex<VecDeque<AwakeTierOfferOutcome>>,
    tier_calls: StdMutex<Vec<ApprovalRequestId>>,
    fallbacks: StdMutex<Vec<Vec<ApprovalRequestId>>>,
}

impl ScriptedWakePort {
    fn new(store: Weak<Mutex<ProviderOperationStore>>) -> Arc<Self> {
        Arc::new(Self {
            saved_states: StdMutex::default(),
            default_saved: StdMutex::new(WakeSavedStateCheck::Open),
            loads: StdMutex::default(),
            default_load: StdMutex::new(WakeSessionLoad::FailedForNow),
            load_calls: watch::channel(0).0,
            hold_load: StdMutex::default(),
            store,
            tier_answers: StdMutex::default(),
            tier_calls: StdMutex::default(),
            fallbacks: StdMutex::default(),
        })
    }

    fn load_count(&self) -> usize {
        *self.load_calls.borrow()
    }

    async fn wait_load_count(&self, expected: usize) {
        let mut rx = self.load_calls.subscribe();
        let _ = rx.wait_for(|count| *count >= expected).await;
    }

    fn push_saved(&self, checks: impl IntoIterator<Item = WakeSavedStateCheck>) {
        self.saved_states.lock().unwrap().extend(checks);
    }

    fn push_loads(&self, outcomes: impl IntoIterator<Item = WakeSessionLoad>) {
        self.loads.lock().unwrap().extend(outcomes);
    }

    fn set_default_load(&self, outcome: WakeSessionLoad) {
        *self.default_load.lock().unwrap() = outcome;
    }

    fn push_tier_answers(&self, answers: impl IntoIterator<Item = AwakeTierOfferOutcome>) {
        self.tier_answers.lock().unwrap().extend(answers);
    }

    fn hold_next_load(&self) -> (Arc<Notify>, Arc<Notify>) {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        *self.hold_load.lock().unwrap() = Some((entered.clone(), release.clone()));
        (entered, release)
    }
}

impl ApprovalNoticeWakePort for ScriptedWakePort {
    fn check_saved_state(&self, _target: &SessionRef) -> BoxFuture<'static, WakeSavedStateCheck> {
        let answer = self
            .saved_states
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| *self.default_saved.lock().unwrap());
        Box::pin(std::future::ready(answer))
    }

    fn load_session(&self, _target: &SessionRef) -> BoxFuture<'static, WakeSessionLoad> {
        let upgraded = self.store.upgrade();
        let hold = self.hold_load.lock().unwrap().take();
        let outcome = self
            .loads
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| *self.default_load.lock().unwrap());
        self.load_calls.send_modify(|count| *count += 1);
        Box::pin(async move {
            let _held_store = upgraded;
            if let Some((entered, release)) = hold {
                entered.notify_one();
                release.notified().await;
            }
            outcome
        })
    }

    fn offer_awake_tiers(
        &self,
        _session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, AwakeTierOfferOutcome> {
        self.tier_calls.lock().unwrap().push(request_id);
        let answer = self
            .tier_answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(AwakeTierOfferOutcome::NotSettled);
        Box::pin(std::future::ready(answer))
    }

    fn enqueue_fallback(
        &self,
        _session: CentralSessionId,
        request_ids: Vec<ApprovalRequestId>,
    ) -> BoxFuture<'static, ()> {
        self.fallbacks.lock().unwrap().push(request_ids);
        Box::pin(std::future::ready(()))
    }
}

#[derive(Clone, Default)]
struct CapturedWarnings(Arc<StdMutex<Vec<String>>>);

impl CapturedWarnings {
    fn warnings(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        self.0.push_str(field.name());
        self.0.push('=');
        self.0.push_str(&format!("{value:?}"));
    }
}

impl<S: tracing::Subscriber> Layer<S> for CapturedWarnings {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if *event.metadata().level() <= tracing::Level::WARN {
            let mut visitor = MessageVisitor(String::new());
            event.record(&mut visitor);
            self.0.lock().unwrap().push(visitor.0);
        }
    }
}

struct WakeRig {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    store: Arc<Mutex<ProviderOperationStore>>,
    supervisor: Arc<ExternalProviderSupervisor>,
    port: Arc<dyn ManagedApprovalNoticePort>,
    wake: Arc<ScriptedWakePort>,
}

async fn setup_wake_rig() -> WakeRig {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new("2026-12-27T12:00:00Z".parse().unwrap()));
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider.sqlite"))
            .await
            .unwrap(),
    ));
    let mut credentials = CredentialsStore::open_in_directory(root.path())
        .await
        .unwrap();
    let write = SessionCredentialWrite::new(
        central_session(),
        MACHINE.parse().unwrap(),
        ORG.to_owned(),
        ENROLLMENT.to_owned(),
        WORKSPACE.parse().unwrap(),
        StoredCredentialHarness::Claude,
        SERVICE.to_owned(),
        "claude-local".to_owned(),
        "sleeping-parent-1".parse().unwrap(),
        vec![1, 2, 3, 4],
    )
    .unwrap();
    credentials
        .save_session_credential(&write, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let credentials_slot = Arc::new(OnceLock::new());
    let _ = credentials_slot.set(Arc::new(Mutex::new(credentials)));
    let supervisor =
        Arc::new(ExternalProviderSupervisor::new(vec![], store.clone(), clock.clone()).unwrap());
    let wake = ScriptedWakePort::new(Arc::downgrade(&store));
    let port = supervisor.approval_notice_delivery_port(
        credentials_slot,
        NoticeBook::default(),
        Some(wake.clone()),
    );
    WakeRig {
        _root: root,
        clock,
        store,
        supervisor,
        port,
        wake,
    }
}

async fn settle_turns() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn failed_load_backs_off_15s_then_30s_and_new_notice_wakes_at_once() {
    let rig = setup_wake_rig().await;
    // Attempt 1 fails -> waits 15 s; Attempt 2 fails -> waits 30 s; Attempt 3 woken early by
    // a new notice; Attempt 3 fails -> waits 60 s; Attempt 4 gives up cleanly so task ends.
    rig.wake.push_loads([
        WakeSessionLoad::FailedForNow,
        WakeSessionLoad::FailedForNow,
        WakeSessionLoad::FailedForNow,
        WakeSessionLoad::GoneForGood("done"),
    ]);

    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(1)).await,
        ApprovalNoticeDelivery::Kept
    );
    rig.wake.wait_load_count(1).await;
    let start = rig.clock.monotonic_now();
    // Wait until attempt 1 parked on its 15 s backoff timer.
    rig.clock
        .not_due_check_now(start.after(Duration::from_secs(15)))
        .await;

    // 14 s is not enough; no second try happens before 15 s.
    rig.clock.advance(Duration::from_secs(14)).unwrap();
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), 1);

    // Duplicate of req(1) offered while waiting changes nothing and starts nothing.
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(1)).await,
        ApprovalNoticeDelivery::Kept
    );
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), 1);

    // At 15 s attempt 2 runs and parks on 30 s backoff (until 45 s).
    rig.clock.advance(Duration::from_secs(1)).unwrap();
    rig.wake.wait_load_count(2).await;
    rig.clock
        .not_due_check_now(start.after(Duration::from_secs(45)))
        .await;
    rig.clock.advance(Duration::from_secs(29)).unwrap();
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), 2);

    // A NEW notice (req(2)) arrives while waiting -> wakes immediately without waiting 30 s!
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(2)).await,
        ApprovalNoticeDelivery::Kept
    );
    rig.wake.wait_load_count(3).await;

    // Attempt 3 failed -> backs off 60 s (until 44 + 60 = 104 s).
    rig.clock
        .not_due_check_now(start.after(Duration::from_secs(104)))
        .await;
    rig.clock.advance(Duration::from_secs(60)).unwrap();
    rig.wake.wait_load_count(4).await;
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_hour_of_failures_logs_once_and_stops_retrying() {
    let warnings = CapturedWarnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));

    let rig = setup_wake_rig().await;
    rig.wake.set_default_load(WakeSessionLoad::FailedForNow);

    let first = req(10);
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), first.clone())
            .await,
        ApprovalNoticeDelivery::Kept
    );
    rig.wake.wait_load_count(1).await;

    // Drive the clock through every backoff step up to the 1-hour expiry window.
    let start = rig.clock.monotonic_now();
    let one_hour = start.after(Duration::from_secs(3600));
    while rig.clock.monotonic_now() < one_hour {
        settle_turns().await;
        let next = rig
            .clock
            .active_waits()
            .into_iter()
            .map(|wait| wait.deadline)
            .min();
        let Some(deadline) = next else {
            break;
        };
        let step = deadline.saturating_duration_since(rig.clock.monotonic_now());
        if step.is_zero() {
            break;
        }
        rig.clock.advance(step).unwrap();
    }
    settle_turns().await;
    let tries_at_hour = rig.wake.load_count();

    // Advancing another hour triggers ZERO further tries.
    rig.clock.advance(Duration::from_secs(3600)).unwrap();
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), tries_at_hour);

    let expired_logs: Vec<_> = warnings
        .warnings()
        .into_iter()
        .filter(|line| line.contains("stopped after one hour"))
        .collect();
    assert_eq!(expired_logs.len(), 1, "{expired_logs:?}");
    assert!(
        expired_logs[0].contains(first.as_str()),
        "{}",
        expired_logs[0]
    );
    assert!(
        rig.wake.fallbacks.lock().unwrap().is_empty(),
        "expired requests already reached Central's window and need no fallback nudge"
    );

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn live_elsewhere_settles_delivered_ids_and_reloads_remaining_after_terminal_closes() {
    let rig = setup_wake_rig().await;
    let (entered, release) = rig.wake.hold_next_load();
    rig.wake.push_loads([
        WakeSessionLoad::LiveElsewhere,
        WakeSessionLoad::GoneForGood("loaded_or_done"),
    ]);
    // For the two notices in the batch: req(1) settles on an awake tier (Settled), while
    // req(2) returns NotSettled and waits for the next try.
    rig.wake.push_tier_answers([
        AwakeTierOfferOutcome::Settled,
        AwakeTierOfferOutcome::NotSettled,
    ]);

    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(1)).await,
        ApprovalNoticeDelivery::Kept
    );
    entered.notified().await;
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(2)).await,
        ApprovalNoticeDelivery::Kept
    );
    release.notify_one();

    // After attempt 1 returns LiveElsewhere, req(1) left the batch and req(2) waits 15 s.
    let start = rig.clock.monotonic_now();
    rig.clock
        .not_due_check_now(start.after(Duration::from_secs(15)))
        .await;
    assert_eq!(*rig.wake.tier_calls.lock().unwrap(), vec![req(1), req(2)]);

    // Terminal closes during the 15 s wait -> attempt 2 runs and finishes with ONLY req(2).
    rig.clock.advance(Duration::from_secs(15)).unwrap();
    rig.wake.wait_load_count(2).await;
    settle_turns().await;
    let fallbacks = rig.wake.fallbacks.lock().unwrap().clone();
    assert_eq!(
        fallbacks,
        vec![vec![req(2)]],
        "req(1) left the batch when settled on the awake tier; only req(2) remained"
    );
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn closed_archived_and_unreadable_saved_states_follow_wake_rules() {
    let warnings = CapturedWarnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));

    let rig = setup_wake_rig().await;

    // Pre-check ClosedOrArchived and MissingRecord -> NotHere, nothing loaded.
    rig.wake.push_saved([
        WakeSavedStateCheck::ClosedOrArchived,
        WakeSavedStateCheck::MissingRecord,
        WakeSavedStateCheck::Unreadable,
    ]);
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(1)).await,
        ApprovalNoticeDelivery::NotHere
    );
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(2)).await,
        ApprovalNoticeDelivery::NotHere
    );
    assert_eq!(
        rig.port.wake_if_managed(central_session(), req(3)).await,
        ApprovalNoticeDelivery::Failed
    );
    assert_eq!(rig.wake.load_count(), 0);

    // Pre-check Open -> starts wake; wake step 1 sees Unreadable -> retries (never closed);
    // attempt 2 sees ClosedOrArchived -> gives up with one warning log & fallback nudge.
    rig.wake.push_saved([
        WakeSavedStateCheck::Open,             // pre-check in wake_if_managed
        WakeSavedStateCheck::Unreadable,       // attempt 1 inside wake -> FailedForNow
        WakeSavedStateCheck::ClosedOrArchived, // attempt 2 inside wake -> GoneForGood
    ]);
    let request = req(4);
    assert_eq!(
        rig.port
            .wake_if_managed(central_session(), request.clone())
            .await,
        ApprovalNoticeDelivery::Kept
    );
    let start = rig.clock.monotonic_now();
    rig.clock
        .not_due_check_now(start.after(Duration::from_secs(15)))
        .await;
    assert_eq!(rig.wake.load_count(), 0);
    assert!(rig.wake.fallbacks.lock().unwrap().is_empty());

    rig.clock.advance(Duration::from_secs(15)).unwrap();
    settle_turns().await;
    assert_eq!(rig.wake.load_count(), 0);
    assert_eq!(
        *rig.wake.fallbacks.lock().unwrap(),
        vec![vec![request.clone()]]
    );
    let given_up: Vec<_> = warnings
        .warnings()
        .into_iter()
        .filter(|line| line.contains("approval wake given up"))
        .collect();
    assert_eq!(given_up.len(), 1, "{given_up:?}");
    assert!(given_up[0].contains(request.as_str()), "{}", given_up[0]);

    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn host_shutdown_during_load_and_during_wait_drains_and_releases_provider_store() {
    // Subcase A: Host stops while a load is in flight (holding an upgraded Arc of the store).
    {
        let rig = setup_wake_rig().await;
        let (entered, _release) = rig.wake.hold_next_load();
        assert_eq!(
            rig.port.wake_if_managed(central_session(), req(1)).await,
            ApprovalNoticeDelivery::Kept
        );
        entered.notified().await;
        let WakeRig {
            store,
            supervisor,
            port,
            wake,
            ..
        } = rig;
        drop(port);
        drop(wake);
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        let owned = Arc::try_unwrap(store)
            .ok()
            .expect("provider_store must be uniquely owned after shutdown during load");
        owned.into_inner().close().await.unwrap();
    }

    // Subcase B: Host stops while a wake is parked on its 15 s retry wait.
    {
        let rig = setup_wake_rig().await;
        rig.wake.set_default_load(WakeSessionLoad::FailedForNow);
        assert_eq!(
            rig.port.wake_if_managed(central_session(), req(2)).await,
            ApprovalNoticeDelivery::Kept
        );
        rig.wake.wait_load_count(1).await;
        let start = rig.clock.monotonic_now();
        rig.clock
            .not_due_check_now(start.after(Duration::from_secs(15)))
            .await;
        let WakeRig {
            store,
            supervisor,
            port,
            wake,
            ..
        } = rig;
        drop(port);
        drop(wake);
        // Shutdown completes immediately without advancing the 15 s clock.
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        let owned = Arc::try_unwrap(store)
            .ok()
            .expect("provider_store must be uniquely owned after shutdown during wait");
        owned.into_inner().close().await.unwrap();
    }
}

#[path = "provider_approval_notice_wake_expiry_test.rs"]
mod provider_approval_notice_wake_expiry_test;
