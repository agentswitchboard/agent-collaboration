//! Managed Central-policy runtime tests: stale invalidation on disconnect, scope-filtered
//! notices, cancel-aware lookup permits, attempt-correlated submission settlement, and
//! cross-Mac policy invalidation.
use super::{
    Arc, AtomicBool, AtomicUsize, BTreeMap, CLAUDE_DEFAULT_POLICY_CADENCE, CancellationToken,
    Duration, Harness, InputId, ManualClock, Ordering, PolicyWarmCadence, ProviderCacheWarmRuntime,
    ProviderSettingKind, RecordingSubmitter, ResolvedSessionWarmPolicy, SessionEvent, SessionRef,
    SettingEvidence, SettingValueId, StdMutex, StopReason, TurnOutcome, WarmChangeNotice,
    WarmChangeScope, WarmHarness, WarmModelFence, WarmPolicyLookup, WarmPolicyResolveFuture,
    WarmPolicyResolver, WarmPromptFuture, WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun,
    WarmSessionScope, cadence, endpoint, fixture_run, lock, mpsc,
};
use std::collections::HashMap as StdHashMap;
use tokio::sync::{Notify, oneshot};

#[path = "provider_cache_warm_model_fence_test.rs"]
mod model_fence_tests;

struct ScriptedPolicyResolver {
    changes: tokio::sync::watch::Sender<()>,
    policy: StdMutex<Option<Option<PolicyWarmCadence>>>,
    scopes: StdMutex<StdHashMap<String, WarmSessionScope>>,
    observed_calls: StdMutex<Vec<(String, WarmHarness)>>,
}

impl ScriptedPolicyResolver {
    fn new(initial: Option<Option<PolicyWarmCadence>>) -> Arc<Self> {
        Arc::new(Self {
            changes: tokio::sync::watch::channel(()).0,
            policy: StdMutex::new(initial),
            scopes: StdMutex::new(StdHashMap::new()),
            observed_calls: StdMutex::new(Vec::new()),
        })
    }

    fn set(&self, policy: Option<Option<PolicyWarmCadence>>) {
        *lock(&self.policy) = policy;
    }

    fn register_scope(&self, local_session_id: &str, scope: WarmSessionScope) {
        lock(&self.scopes).insert(local_session_id.to_owned(), scope);
    }

    fn calls(&self) -> Vec<(String, WarmHarness)> {
        lock(&self.observed_calls).clone()
    }
}

impl WarmPolicyResolver for ScriptedPolicyResolver {
    fn changes(&self) -> Option<futures_util::stream::BoxStream<'static, Option<WarmChangeScope>>> {
        Some(Box::pin(futures_util::stream::unfold(
            self.changes.subscribe(),
            |mut rx| async move {
                rx.changed().await.ok()?;
                Some((None, rx))
            },
        )))
    }

    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
        _confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        let local_id = String::from(target.session_id);
        lock(&self.observed_calls).push((local_id.clone(), harness));
        let current = *lock(&self.policy);
        let scope = lock(&self.scopes).get(&local_id).cloned();
        Box::pin(async move {
            match current {
                Some(cadence) => {
                    WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy { cadence, scope })
                }
                None => WarmPolicyLookup::Unavailable { scope },
            }
        })
    }
}

fn managed_harness(
    harness_kind: WarmHarness,
    fallback: Option<PolicyWarmCadence>,
    resolver: Arc<dyn WarmPolicyResolver>,
) -> Harness {
    let clock = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z"
            .parse()
            .unwrap_or_else(|error| panic!("start time: {error:?}")),
    ));
    let (sender, receiver) = mpsc::unbounded_channel();
    let submitter = Arc::new(RecordingSubmitter {
        attempts: AtomicUsize::new(0),
        refusals_left: AtomicUsize::new(0),
        sent: sender,
    });
    let warm = ProviderCacheWarmRuntime::for_managed(
        harness_kind,
        None,
        fallback,
        endpoint(),
        clock.clone(),
        submitter.clone(),
        Arc::default(),
    );
    warm.install_policy_resolver(resolver);
    Harness {
        clock,
        submitter,
        sent: receiver,
        warm,
    }
}

fn scope(central_id: &str, machine_id: &str) -> WarmSessionScope {
    WarmSessionScope {
        organization_id: "019f0000-0000-7000-8000-00000000c001".to_owned(),
        workspace_id: "019f0000-0000-7000-8000-00000000w001".to_owned(),
        machine_id: machine_id.to_owned(),
        central_session_id: central_id.to_owned(),
    }
}

#[tokio::test]
async fn ten_idle_minutes_fire_twice_without_another_policy_read() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    let mut harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
    harness.real_turn("session-claude", "real");
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 1);
    for turn in ["warm-1", "warm-2"] {
        harness.advance(Duration::from_secs(240)).await;
        let (_, input) = harness.next_sent().expect("local warm deadline");
        harness.warm_turn("session-claude", turn, &input);
        harness.settle().await;
    }
    harness.advance(Duration::from_secs(120)).await;
    assert_eq!(harness.attempts(), 2);
    assert_eq!(resolver.calls().len(), 1);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn central_override_changes_claude_cadence() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(15, 1))));
    let mut harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-claude", "turn-1");
    harness.settle().await;

    harness.advance(Duration::from_secs(5 * 60)).await;
    harness.advance(Duration::from_secs(5 * 60)).await;
    harness.advance(Duration::from_secs(4 * 60)).await;
    assert!(harness.next_sent().is_none(), "14m is before 15m override");

    harness.advance(Duration::from_secs(60)).await;
    let (_, input_id) = harness.next_sent().expect("15m override fires warm prompt");
    harness.warm_turn("session-claude", "warm-1", &input_id);
    harness.settle().await;
    assert!(
        resolver
            .calls()
            .iter()
            .all(|(_, h)| *h == WarmHarness::Claude)
    );
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn central_override_disables_claude_and_survives_subsequent_outage() {
    let resolver = ScriptedPolicyResolver::new(Some(None));
    let mut harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-claude", "turn-1");
    harness.settle().await;

    harness.advance(Duration::from_secs(5 * 60)).await;
    assert!(harness.next_sent().is_none());

    resolver.set(None);
    harness.real_turn("session-claude", "turn-2");
    harness.settle().await;
    for _ in 0..12 {
        harness.advance(Duration::from_secs(5 * 60)).await;
    }
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 0);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn disable_acknowledged_before_first_session_turn_suppresses_compiled_fallback() {
    // 1. Fresh observer: deterministic forced interleaving reproducing the original pre-lock
    //    race. Thread A enters `cell()` on a brand-new observer (ZERO prior invalidations) and
    //    pauses right before locking `self.sessions`; Thread B then runs `notify_policy_changed`
    //    while the session map is still empty; Thread A resumes, locks `self.sessions`, inserts
    //    the cell, and finishes its turn during a Central outage.
    {
        let resolver = ScriptedPolicyResolver::new(None);
        resolver.register_scope(
            "raced-claude-session",
            scope("019f0000-0000-7000-8000-00000000r001", "mac-1"),
        );
        let mut harness = managed_harness(
            WarmHarness::Claude,
            Some(CLAUDE_DEFAULT_POLICY_CADENCE),
            resolver,
        );
        let entered_cell = Arc::new(std::sync::Barrier::new(2));
        let notice_completed = Arc::new(std::sync::Barrier::new(2));
        let entered_hook = Arc::clone(&entered_cell);
        let release_hook = Arc::clone(&notice_completed);
        *lock(&harness.warm.inner.before_cell_map_lock) = Some(Arc::new(move || {
            entered_hook.wait();
            release_hook.wait();
        }));
        let warm_a = Arc::clone(&harness.warm);
        let warm_b = Arc::clone(&harness.warm);
        let run = fixture_run();
        std::thread::scope(|s| {
            s.spawn(|| {
                warm_a.observe_live_event(
                    "raced-claude-session",
                    run,
                    &SessionEvent::TurnStarted {
                        turn_id: "turn-race".to_owned(),
                        input_id: InputId::new("real-race").expect("id"),
                    },
                );
            });
            s.spawn(|| {
                // Wait until Thread A is inside `cell()` right before locking `self.sessions`.
                entered_cell.wait();
                warm_b.notify_policy_changed(&WarmChangeNotice {
                    scope: WarmChangeScope::Session(
                        "019f0000-0000-7000-8000-00000000r001".to_owned(),
                    ),
                    harness: WarmHarness::Claude,
                });
                // Now allow Thread A to acquire `self.sessions` and insert the new cell.
                notice_completed.wait();
            });
        });
        harness.end_turn("raced-claude-session", "turn-race");
        harness.settle().await;
        for _ in 0..12 {
            harness.advance(Duration::from_secs(5 * 60)).await;
        }
        assert!(
            harness.next_sent().is_none(),
            "first disable racing before session-map lock must suppress compiled 55m fallback"
        );
        assert_eq!(harness.attempts(), 0);
        harness.warm.shutdown().await;
    }

    // 2. Separate fresh observer: serial disable acknowledged before any turn starts.
    {
        let resolver = ScriptedPolicyResolver::new(None);
        resolver.register_scope(
            "brand-new-claude-session",
            scope("019f0000-0000-7000-8000-00000000f002", "mac-1"),
        );
        let mut harness = managed_harness(
            WarmHarness::Claude,
            Some(CLAUDE_DEFAULT_POLICY_CADENCE),
            resolver,
        );
        harness.warm.notify_policy_changed(&WarmChangeNotice {
            scope: WarmChangeScope::Session("019f0000-0000-7000-8000-00000000f002".to_owned()),
            harness: WarmHarness::Claude,
        });
        harness.real_turn("brand-new-claude-session", "turn-1");
        harness.settle().await;
        for _ in 0..12 {
            harness.advance(Duration::from_secs(5 * 60)).await;
        }
        assert!(
            harness.next_sent().is_none(),
            "serial disable acknowledged before first cell creation must suppress compiled 55m fallback"
        );
        assert_eq!(harness.attempts(), 0);
        harness.warm.shutdown().await;
    }
}

#[tokio::test]
async fn scoped_refresh_suppresses_fallback_only_for_matching_sessions() {
    let resolver = ScriptedPolicyResolver::new(None);
    resolver.register_scope("local-a", scope("central-a", "mac-1"));
    resolver.register_scope("local-b", scope("central-b", "mac-1"));
    resolver.register_scope("local-c", scope("central-c", "mac-1"));
    resolver.register_scope(
        "local-ws-other",
        WarmSessionScope {
            organization_id: "019f0000-0000-7000-8000-00000000c001".to_owned(),
            workspace_id: "019f0000-0000-7000-8000-00000000w002".to_owned(),
            machine_id: "mac-1".to_owned(),
            central_session_id: "central-ws-other".to_owned(),
        },
    );
    let mut harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );

    // `local-c` is ALREADY in its first turn (scope not yet cached) when `central-a` changes.
    let in_c = InputId::new("real-c").expect("id");
    harness.start_turn("local-c", "turn-c", &in_c);

    // Scoped change targeting ONLY `central-a` arrives before `local-a` or `local-b` cells exist.
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });

    // End turns for all three during a Central outage (resolver returns Unavailable + local scope).
    harness.real_turn("local-a", "turn-a");
    harness.real_turn("local-b", "turn-b");
    harness.end_turn("local-c", "turn-c");
    harness.settle().await;

    for seconds in [5, 30, 3300 - 35] {
        harness.advance(Duration::from_secs(seconds)).await;
    }
    let mut warmed = Vec::new();
    while let Some((target, _)) = harness.next_sent() {
        warmed.push(String::from(target.session_id));
    }
    warmed.sort();
    assert_eq!(warmed, ["local-b", "local-c"]);
    assert_eq!(resolver.calls().len(), 9);
    resolver.set(Some(Some(cadence(59, 2))));
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 10);
    harness.advance(Duration::from_secs(240)).await;
    let (target, _) = harness.next_sent().unwrap();
    assert_eq!(String::from(target.session_id), "local-a");
    assert!(harness.next_sent().is_none());

    harness.real_turn("local-ws-other", "other");
    harness.settle().await;
    let before = resolver.calls().len();
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Workspace("019f0000-0000-7000-8000-00000000w001".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.settle().await;
    let mut refreshed: Vec<_> = resolver.calls()[before..]
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    refreshed.sort();
    assert_eq!(refreshed, ["local-a", "local-b", "local-c"]);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn acknowledged_disable_suppresses_warming_even_if_central_disconnects_before_refresh() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    resolver.register_scope("session-claude", scope("central-a", "mac-1"));
    let mut harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-claude", "turn-1");
    harness.settle().await;

    // Central disconnects right after acknowledging a disable mutation.
    resolver.set(None);
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.settle().await;

    // Advance well past both 4m and 55m: stale policy must NEVER warm!
    for _ in 0..12 {
        harness.advance(Duration::from_secs(5 * 60)).await;
    }
    assert!(
        harness.next_sent().is_none(),
        "acknowledged mutation followed by outage must never warm on stale Enabled policy"
    );
    assert_eq!(harness.attempts(), 0);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn session_disable_during_first_turn_before_scope_cached_suppresses_compiled_fallback() {
    // Session starts its first real turn with NO prior Central lookup (scope is None).
    // A session-scoped disable carrying a Central session ID (different from local ID)
    // arrives during the first turn, and Central disconnects before the turn ends.
    let resolver = ScriptedPolicyResolver::new(None);
    let mut harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver,
    );
    let input = InputId::new("real-first").expect("id");
    harness.start_turn("local-claude-1", "turn-1", &input);

    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("019f0000-0000-7000-8000-00000000f001".to_owned()),
        harness: WarmHarness::Claude,
    });

    harness.end_turn("local-claude-1", "turn-1");
    harness.settle().await;

    for _ in 0..12 {
        harness.advance(Duration::from_secs(5 * 60)).await;
    }
    assert!(
        harness.next_sent().is_none(),
        "session-scoped disable before first lookup must suppress compiled 55m fallback"
    );
    assert_eq!(harness.attempts(), 0);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn session_and_machine_scoped_notices_leave_unrelated_same_harness_sessions_untouched() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    resolver.register_scope("session-a", scope("central-a", "mac-1"));
    resolver.register_scope("session-b", scope("central-b", "mac-1"));
    let harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-a", "turn-1");
    harness.real_turn("session-b", "turn-1");
    harness.settle().await;
    let baseline_b_calls = resolver
        .calls()
        .into_iter()
        .filter(|(id, _)| id == "session-b")
        .count();

    // Machine notice for a different Mac touches neither session!
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Machine("mac-other".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.settle().await;
    assert_eq!(
        resolver
            .calls()
            .into_iter()
            .filter(|(id, _)| id == "session-b")
            .count(),
        baseline_b_calls
    );

    // Session notice for central-a refreshes ONLY session-a; session-b stays armed with zero lookups!
    resolver.set(Some(None));
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.settle().await;
    let after_a_notice_b_calls = resolver
        .calls()
        .into_iter()
        .filter(|(id, _)| id == "session-b")
        .count();
    assert_eq!(
        after_a_notice_b_calls, baseline_b_calls,
        "session-scoped notice for A must not queue lookups for unrelated session B"
    );
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn remote_cross_mac_enable_arms_idle_cursor_session_without_local_hook() {
    let resolver = ScriptedPolicyResolver::new(Some(None));
    let mut harness = managed_harness(WarmHarness::Cursor, None, resolver.clone());
    harness.real_turn("session-cursor", "turn-1");
    harness.settle().await;

    resolver.set(Some(Some(cadence(10, 2))));
    resolver.changes.send_replace(());
    harness.settle().await;
    harness.advance(Duration::from_secs(5 * 60)).await;
    assert!(harness.next_sent().is_none());

    harness.advance(Duration::from_secs(5 * 60)).await;
    assert!(harness.next_sent().is_some());
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn mid_idle_central_disable_and_cadence_increase_are_respected_at_fire_time() {
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    let mut harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
    harness.real_turn("session-claude", "turn-1");
    harness.settle().await;

    harness.advance(Duration::from_secs(2 * 60)).await;
    resolver.set(Some(None));
    resolver.changes.send_replace(());
    harness.settle().await;
    harness.advance(Duration::from_secs(2 * 60)).await;
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 0);

    // Next real turn with cadence increase mid-idle from 4m -> 10m.
    harness.real_turn("session-claude", "turn-2");
    resolver.set(Some(Some(cadence(4, 2))));
    resolver.changes.send_replace(());
    harness.settle().await;
    harness.advance(Duration::from_secs(2 * 60)).await;
    resolver.set(Some(Some(cadence(10, 2))));
    resolver.changes.send_replace(());
    harness.settle().await;
    harness.advance(Duration::from_secs(2 * 60)).await;
    assert!(harness.next_sent().is_none(), "increased cadence re-arms");
    harness.advance(Duration::from_secs(5 * 60)).await;
    assert!(harness.next_sent().is_none(), "9m is still before 10m");
    harness.advance(Duration::from_secs(60)).await;
    assert!(harness.next_sent().is_some(), "fires at 10m from turn end");
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn offline_resolver_falls_back_to_compiled_defaults_when_never_resolved() {
    let claude_resolver = ScriptedPolicyResolver::new(None);
    let mut claude = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        claude_resolver.clone(),
    );
    claude.real_turn("session-claude", "turn-1");
    claude.settle().await;
    assert_eq!(claude_resolver.calls().len(), 1);
    for (seconds, calls) in [(4, 1), (1, 2), (29, 2), (1, 3), (55 * 60 - 36, 3)] {
        claude.advance(Duration::from_secs(seconds)).await;
        assert_eq!(claude_resolver.calls().len(), calls);
        assert_eq!(claude.attempts(), 0);
    }
    claude.advance(Duration::from_secs(1)).await;
    let (_, input) = claude.next_sent().expect("Claude fallback at 55 minutes");
    assert_eq!(claude_resolver.calls().len(), 3);
    assert!(
        lock(&lock(&claude.warm.inner.sessions).sessions["session-claude"])
            .resolved_model
            .is_none()
    );

    claude_resolver.set(Some(None));
    claude.warm_turn("session-claude", "warm-1", &input);
    claude.settle().await;
    assert_eq!(claude_resolver.calls().len(), 4);
    claude.advance(Duration::from_secs(55 * 60)).await;
    assert_eq!(claude.attempts(), 1);
    assert!(claude.next_sent().is_none());
    claude.warm.shutdown().await;

    let cursor_resolver = ScriptedPolicyResolver::new(None);
    let mut cursor = managed_harness(WarmHarness::Cursor, None, cursor_resolver.clone());
    cursor.real_turn("session-cursor", "turn-1");
    cursor.settle().await;
    for seconds in [5, 30, 3600] {
        cursor.advance(Duration::from_secs(seconds)).await;
    }
    assert_eq!(cursor_resolver.calls().len(), 3);
    assert_eq!(cursor.attempts(), 0);
    assert!(cursor.next_sent().is_none());
    cursor.warm.shutdown().await;
}

#[path = "provider_cache_warm_concurrency_test.rs"]
mod concurrency_tests;

#[path = "provider_cache_warm_missed_ping_test.rs"]
mod missed_ping_tests;

#[tokio::test]
async fn restored_policy_counts_the_two_hours_before_clock_origin() {
    use router_clock::ClockNow;
    let window = Duration::from_secs(3 * 3600);
    for (age, every, delay, expected) in [
        // 2h before origin + 3599s = 10799s < 3h window: on-time cadence fires 1.
        (7200, Duration::from_secs(10_799), 3599, 1),
        // 2h before origin + 3600s = 10800s == 3h window: expired window fires 0.
        (7200, Duration::from_secs(10_800), 3600, 0),
        // 2h before origin on 55m cadence: target_fire was missed 65m ago -> fires 0.
        (7200, Duration::from_secs(55 * 60), 3599, 0),
        // Beyond the 3h HISTORY_WINDOW -> ignored, fires 0.
        (10_801, Duration::from_secs(55 * 60), 0, 0),
    ] {
        let resolver = ScriptedPolicyResolver::new(Some(Some(PolicyWarmCadence {
            every,
            keep_warm_for: window,
        })));
        let harness = managed_harness(WarmHarness::Claude, None, resolver);
        let id = "restored";
        let run = fixture_run();
        harness
            .warm
            .observe_session_settings(id, run, &BTreeMap::new());
        let end = harness.clock.utc_now().timestamp_millis() - age * 1000;
        harness.warm.inner.seed_history(id, run, end);
        harness.advance(Duration::from_secs(delay)).await;
        assert_eq!(
            harness.attempts(),
            expected,
            "age {age}, every {every:?}, delay {delay}"
        );
        harness.warm.shutdown().await;
    }
}

#[tokio::test]
async fn unavailable_policy_retries_once_then_arms_the_confirmed_cadence() {
    let resolver = ScriptedPolicyResolver::new(None);
    let mut harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
    harness.real_turn("session-claude", "real");
    harness.settle().await;
    resolver.set(Some(Some(cadence(4, 2))));
    harness.advance(Duration::from_secs(4)).await;
    assert_eq!(resolver.calls().len(), 1);
    harness.advance(Duration::from_secs(1)).await;
    assert_eq!(resolver.calls().len(), 2);
    harness.advance(Duration::from_secs(235)).await;
    assert!(harness.next_sent().is_some());
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn unavailable_policy_parks_without_fallback_until_a_new_turn() {
    let resolver = ScriptedPolicyResolver::new(None);
    let mut harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
    harness.real_turn("session-claude", "first");
    harness.settle().await;
    for (seconds, count) in [(5, 2), (29, 2), (1, 3), (600, 3)] {
        harness.advance(Duration::from_secs(seconds)).await;
        assert_eq!(resolver.calls().len(), count);
        assert_eq!(harness.attempts(), 0);
    }
    assert!(
        lock(&lock(&harness.warm.inner.sessions).sessions["session-claude"])
            .resolved_model
            .is_none()
    );
    resolver.set(Some(Some(cadence(4, 2))));
    harness.real_turn("session-claude", "second");
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 4);
    harness.advance(Duration::from_secs(240)).await;
    assert!(harness.next_sent().is_some());
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn confirmed_disable_survives_an_unavailable_policy_refresh() {
    let resolver = ScriptedPolicyResolver::new(Some(None));
    let harness = managed_harness(
        WarmHarness::Claude,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-claude", "first");
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 1);

    resolver.set(None);
    resolver.changes.send_replace(());
    harness.settle().await;
    for (seconds, count) in [(5, 3), (30, 4), (55 * 60, 4)] {
        harness.advance(Duration::from_secs(seconds)).await;
        assert_eq!(resolver.calls().len(), count);
        assert_eq!(harness.attempts(), 0);
    }
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn policy_push_disables_an_armed_antigravity_fallback() {
    let resolver = ScriptedPolicyResolver::new(None);
    let mut harness = managed_harness(
        WarmHarness::Antigravity,
        Some(crate::provider_cache_warm::ANTIGRAVITY_DEFAULT_POLICY_CADENCE),
        resolver.clone(),
    );
    harness.real_turn("session-ag", "first");
    harness.settle().await;
    for seconds in [5, 30, 25 * 60 - 36] {
        harness.advance(Duration::from_secs(seconds)).await;
        assert_eq!(harness.attempts(), 0);
    }
    harness.advance(Duration::from_secs(1)).await;
    let (_, input) = harness
        .next_sent()
        .expect("Antigravity fallback at 25 minutes");
    assert_eq!(resolver.calls().len(), 3);

    harness.warm_turn("session-ag", "warm-1", &input);
    harness.settle().await;
    for seconds in [5, 30] {
        harness.advance(Duration::from_secs(seconds)).await;
    }
    assert!(
        lock(&lock(&harness.warm.inner.sessions).sessions["session-ag"])
            .timer_task
            .is_some()
    );
    resolver.set(Some(None));
    resolver.changes.send_replace(());
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 7);
    harness.advance(Duration::from_secs(25 * 60)).await;
    assert_eq!(harness.attempts(), 1);
    harness.warm.shutdown().await;
}

#[tokio::test]
async fn policy_push_interrupts_a_pending_retry_without_an_extra_lookup() {
    let resolver = ScriptedPolicyResolver::new(None);
    let harness = managed_harness(WarmHarness::Claude, None, resolver.clone());
    harness.real_turn("session-claude", "first");
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 1);
    resolver.set(Some(None));
    resolver.changes.send_replace(());
    harness.settle().await;
    assert_eq!(resolver.calls().len(), 2);
    harness.advance(Duration::from_secs(600)).await;
    assert_eq!(resolver.calls().len(), 2);
    assert_eq!(harness.attempts(), 0);
    harness.warm.shutdown().await;
}
