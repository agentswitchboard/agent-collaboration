use super::{
    Arc, AtomicBool, AtomicUsize, CLAUDE_DEFAULT_POLICY_CADENCE, CancellationToken, Duration,
    InputId, ManualClock, Notify, Ordering, ProviderCacheWarmRuntime, RecordingSubmitter,
    ResolvedSessionWarmPolicy, ScriptedPolicyResolver, SessionEvent, SessionRef, SettingValueId,
    StdMutex, StopReason, TurnOutcome, WarmChangeNotice, WarmChangeScope, WarmHarness,
    WarmModelFence, WarmPolicyLookup, WarmPolicyResolveFuture, WarmPolicyResolver,
    WarmPromptFuture, WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun, cadence, endpoint,
    fixture_run, lock, mpsc, oneshot, scope,
};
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
            _previous_pings: u32,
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
                    Err(WarmPromptRefusalReason::SessionBusy)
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
            &cell.machine.phase,
            provider_session_machines::session_warm_machine::SessionWarmState::SubmittingWarm { .. }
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
async fn cancelled_invalidation_drops_out_before_consuming_a_lookup_permit() {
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

    // Saturate both lookup permits before invalidation.
    let permit1 = warm.inner.resolve_permits.acquire().await.expect("p1");
    let permit2 = warm.inner.resolve_permits.acquire().await.expect("p2");
    let calls_before = lock(&resolver.calls).len();

    // Deterministically observe that the refresh reached permit acquisition BEFORE cancelling!
    let waiting_for_permit = warm.inner.permit_wait_entered.notified();
    tokio::pin!(waiting_for_permit);
    waiting_for_permit.as_mut().enable();
    warm.notify_policy_changed(&WarmChangeNotice {
        scope: WarmChangeScope::Session("central-a".to_owned()),
        harness: WarmHarness::Claude,
    });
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
    // WHILE BOTH PERMITS ARE STILL HELD, the cancelled refresh task must have already exited
    // its permit-acquisition select! (If the cancel branch were removed from acquire(), the
    // task would remain blocked here until permits were dropped.)
    assert!(
        lock(&warm.inner.tasks)
            .iter()
            .all(tokio::task::JoinHandle::is_finished),
        "cancelled refresh task must finish immediately while both permits are still held"
    );
    drop((permit1, permit2));
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    assert_eq!(
        lock(&resolver.calls).len(),
        calls_before,
        "cancelled refresh must exit before calling resolver"
    );
    warm.shutdown().await;
}
