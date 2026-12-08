//! Managed Central-policy runtime tests: stale invalidation on disconnect, scope-filtered
//! notices, cancel-aware lookup permits, attempt-correlated submission settlement, and
//! bounded cross-Mac remote polling.
use super::*;
use std::collections::HashMap as StdHashMap;
use tokio::sync::{Notify, oneshot};

#[path = "provider_cache_warm_model_fence_test.rs"]
mod model_fence_tests;

struct ScriptedPolicyResolver {
    policy: StdMutex<Option<Option<PolicyWarmCadence>>>,
    scopes: StdMutex<StdHashMap<String, WarmSessionScope>>,
    observed_calls: StdMutex<Vec<(String, WarmHarness)>>,
}

impl ScriptedPolicyResolver {
    fn new(initial: Option<Option<PolicyWarmCadence>>) -> Arc<Self> {
        Arc::new(Self {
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
        "2026-11-15T00:00:00Z".parse().expect("start time"),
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
async fn scoped_disable_preserves_offline_compiled_fallback_for_unrelated_future_sessions() {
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
        resolver,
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

    // Advance 55m: `local-b` and `local-c` MUST still warm on compiled 55m fallback,
    // while `local-a` (which matched `Session("central-a")`) MUST stay suppressed!
    for _ in 0..11 {
        harness.advance(Duration::from_secs(5 * 60)).await;
    }
    let mut warmed = Vec::new();
    while let Some((target, _)) = harness.next_sent() {
        warmed.push(String::from(target.session_id));
    }
    warmed.sort();
    assert_eq!(
        warmed,
        vec!["local-b".to_owned(), "local-c".to_owned()],
        "session-scoped notice must suppress only matching session while preserving fallback for unrelated sessions"
    );

    // Now test Workspace-scoped notice: suppresses workspace w001 (`local-b`) for future runs,
    // while preserving compiled fallback for a brand-new session in workspace w002 (`local-ws-other`).
    harness.warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Workspace("019f0000-0000-7000-8000-00000000w001".to_owned()),
        harness: WarmHarness::Claude,
    });
    harness.real_turn("local-ws-other", "turn-w2");
    harness.settle().await;
    for _ in 0..11 {
        harness.advance(Duration::from_secs(5 * 60)).await;
    }
    let mut second_wave = Vec::new();
    while let Some((target, _)) = harness.next_sent() {
        second_wave.push(String::from(target.session_id));
    }
    assert_eq!(
        second_wave,
        vec!["local-ws-other".to_owned()],
        "workspace-scoped notice must suppress only matching workspace while preserving other workspaces"
    );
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
    harness.advance(Duration::from_secs(2 * 60)).await;
    assert!(harness.next_sent().is_none());
    assert_eq!(harness.attempts(), 0);

    // Next real turn with cadence increase mid-idle from 4m -> 10m.
    resolver.set(Some(Some(cadence(4, 2))));
    harness.real_turn("session-claude", "turn-2");
    harness.settle().await;
    harness.advance(Duration::from_secs(2 * 60)).await;
    resolver.set(Some(Some(cadence(10, 2))));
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
        claude_resolver,
    );
    claude.real_turn("session-claude", "turn-1");
    claude.settle().await;
    for _ in 0..11 {
        claude.advance(Duration::from_secs(5 * 60)).await;
    }
    assert!(claude.next_sent().is_some());
    claude.warm.shutdown().await;

    let cursor_resolver = ScriptedPolicyResolver::new(None);
    let mut cursor = managed_harness(WarmHarness::Cursor, None, cursor_resolver);
    cursor.real_turn("session-cursor", "turn-1");
    cursor.settle().await;
    for _ in 0..12 {
        cursor.advance(Duration::from_secs(5 * 60)).await;
    }
    assert!(cursor.next_sent().is_none());
    cursor.warm.shutdown().await;
}

#[tokio::test]
async fn stale_warm_submission_completion_cannot_clear_newer_submission_fence() {
    struct GatedSubmitter {
        call_num: AtomicUsize,
        first_entered: Notify,
        first_finished: AtomicBool,
        first_release: StdMutex<Option<oneshot::Receiver<()>>>,
        second_fence: StdMutex<Option<CancellationToken>>,
        second_entered: Notify,
        second_release: StdMutex<Option<oneshot::Receiver<()>>>,
    }

    impl WarmPromptSubmitter for GatedSubmitter {
        fn submit_warm_prompt(
            &self,
            _target: SessionRef,
            _run: WarmRun,
            _input_id: InputId,
            fence: CancellationToken,
            _model: WarmModelFence,
        ) -> WarmPromptFuture<'_> {
            let n = self.call_num.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if n == 0 {
                    self.first_entered.notify_one();
                    let rx = lock(&self.first_release).take();
                    if let Some(rx) = rx {
                        let _ = rx.await;
                    }
                    self.first_finished.store(true, Ordering::SeqCst);
                    Err(WarmPromptRefused)
                } else {
                    *lock(&self.second_fence) = Some(fence);
                    self.second_entered.notify_one();
                    let rx = lock(&self.second_release).take();
                    if let Some(rx) = rx {
                        let _ = rx.await;
                    }
                    Ok(())
                }
            })
        }
    }

    let (tx1, rx1) = oneshot::channel();
    let (tx2, rx2) = oneshot::channel();
    let submitter = Arc::new(GatedSubmitter {
        call_num: AtomicUsize::new(0),
        first_entered: Notify::new(),
        first_finished: AtomicBool::new(false),
        first_release: StdMutex::new(Some(rx1)),
        second_fence: StdMutex::new(None),
        second_entered: Notify::new(),
        second_release: StdMutex::new(Some(rx2)),
    });
    let clock = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z".parse().expect("start"),
    ));
    let resolver = ScriptedPolicyResolver::new(Some(Some(cadence(4, 2))));
    resolver.register_scope("session-a", scope("central-a", "mac-1"));
    let warm = ProviderCacheWarmRuntime::for_managed(
        WarmHarness::Claude,
        None,
        Some(CLAUDE_DEFAULT_POLICY_CADENCE),
        endpoint(),
        clock.clone(),
        submitter.clone(),
        Arc::default(),
    );
    warm.install_policy_resolver(resolver);

    let run = fixture_run();
    warm.observe_live_event(
        "session-a",
        run,
        &SessionEvent::TurnStarted {
            turn_id: "t1".to_owned(),
            input_id: InputId::new("in-1").expect("id"),
        },
    );
    warm.observe_live_event(
        "session-a",
        run,
        &SessionEvent::TurnEnded {
            turn_id: "t1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    // Attempt #1 fires at 4m and blocks inside submitter.
    clock.advance(Duration::from_secs(4 * 60)).expect("advance");
    submitter.first_entered.notified().await;

    // Local mutation refreshes policy (cancelling attempt #1's fence) and immediately re-arms
    // at 4m (already elapsed -> fires attempt #2 immediately on next tick).
    warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });
    submitter.second_entered.notified().await;

    // Attempt #1 must STILL be in flight while attempt #2 has already entered Warming!
    assert!(
        !submitter.first_finished.load(Ordering::SeqCst),
        "attempt #1 must settle AFTER attempt #2 enters Warming so the attempt_id guard is exercised"
    );

    // Now release stale attempt #1: it must NOT clear attempt #2's active submission or fence!
    let _ = tx1.send(());
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(submitter.first_finished.load(Ordering::SeqCst));
    {
        let cell_ref = lock(&warm.inner.sessions)
            .sessions
            .get("session-a")
            .cloned()
            .expect("session cell");
        let cell = lock(&cell_ref);
        assert!(
            cell.active_submission.is_some(),
            "stale attempt #1 completion must not clear attempt #2's fence"
        );
        assert!(matches!(
            cell.managed.phase(),
            provider_session_machines::cache_warm_policy::ManagedWarmPhase::Warming { .. }
        ));
    }
    assert!(
        !lock(&submitter.second_fence)
            .as_ref()
            .expect("second fence")
            .is_cancelled()
    );
    let _ = tx2.send(());
    warm.shutdown().await;
}

#[tokio::test]
async fn cancelled_timer_drops_out_before_consuming_a_lookup_permit() {
    struct BlockingResolver {
        block_calls: AtomicUsize,
        release: Notify,
        calls: StdMutex<Vec<String>>,
    }

    impl WarmPolicyResolver for BlockingResolver {
        fn resolve_policy<'a>(
            &'a self,
            target: SessionRef,
            _harness: WarmHarness,
            _confirmed_model: Option<SettingValueId>,
        ) -> WarmPolicyResolveFuture<'a> {
            let id = String::from(target.session_id);
            lock(&self.calls).push(id);
            let should_block = self
                .block_calls
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            Box::pin(async move {
                if should_block {
                    self.release.notified().await;
                }
                WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
                    cadence: Some(cadence(4, 2)),
                    scope: None,
                })
            })
        }
    }

    let resolver = Arc::new(BlockingResolver {
        block_calls: AtomicUsize::new(0),
        release: Notify::new(),
        calls: StdMutex::new(Vec::new()),
    });
    let clock = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z".parse().expect("start"),
    ));
    let (sender, _rx) = mpsc::unbounded_channel();
    let submitter = Arc::new(RecordingSubmitter {
        attempts: AtomicUsize::new(0),
        refusals_left: AtomicUsize::new(0),
        sent: sender,
    });
    let warm = ProviderCacheWarmRuntime::for_managed(
        WarmHarness::Claude,
        None,
        None,
        endpoint(),
        clock.clone(),
        submitter,
        Arc::default(),
    );
    warm.install_policy_resolver(resolver.clone());

    let run = fixture_run();
    warm.observe_live_event(
        "session-a",
        run,
        &SessionEvent::TurnStarted {
            turn_id: "t1".to_owned(),
            input_id: InputId::new("in-1").expect("id"),
        },
    );
    warm.observe_live_event(
        "session-a",
        run,
        &SessionEvent::TurnEnded {
            turn_id: "t1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    // Saturate both lookup permits before advancing the timer.
    let permit1 = warm.inner.resolve_permits.acquire().await.expect("p1");
    let permit2 = warm.inner.resolve_permits.acquire().await.expect("p2");
    let calls_before = lock(&resolver.calls).len();

    // Deterministically observe that the timer reached permit acquisition BEFORE cancelling!
    let waiting_for_permit = warm.inner.permit_wait_entered.notified();
    tokio::pin!(waiting_for_permit);
    waiting_for_permit.as_mut().enable();
    clock.advance(Duration::from_secs(4 * 60)).expect("advance");
    waiting_for_permit.await;
    tokio::task::yield_now().await;

    warm.observe_live_event(
        "session-a",
        run,
        &SessionEvent::TurnStarted {
            turn_id: "t2".to_owned(),
            input_id: InputId::new("in-2").expect("id"),
        },
    );
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    // WHILE BOTH PERMITS ARE STILL HELD, the cancelled timer task must have already exited
    // its permit-acquisition select! (If the cancel branch were removed from acquire(), the
    // task would remain blocked here until permits were dropped.)
    assert!(
        lock(&warm.inner.tasks)
            .iter()
            .all(tokio::task::JoinHandle::is_finished),
        "cancelled timer task must finish immediately while both permits are still held"
    );
    drop((permit1, permit2));
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    assert_eq!(
        lock(&resolver.calls).len(),
        calls_before,
        "cancelled timer must exit before calling resolver"
    );
    warm.shutdown().await;
}
