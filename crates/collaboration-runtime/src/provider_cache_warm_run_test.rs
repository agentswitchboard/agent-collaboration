//! Ordered owner histories and delayed policy completions.
use super::*;

#[derive(Clone, Copy, Debug)]
enum WarmHistoryAction {
    Settings(Option<&'static str>),
    Forget,
    TurnStarted,
    TurnEnded,
    RealTurn,
    Unloaded,
    ConflictingOwner,
    Notice,
    Advance,
}

#[derive(Default)]
struct ExpectedSessionRun {
    live: Option<RunOrder>,
    unloaded: Option<RunOrder>,
    model: Option<(RunOrder, &'static str)>,
}

impl ExpectedSessionRun {
    fn admits(&self, order: RunOrder) -> bool {
        self.live.is_none_or(|live| order >= live)
            && self.unloaded.is_none_or(|unloaded| order > unloaded)
    }

    fn forget(&mut self, order: RunOrder) {
        if self.model.is_some_and(|(known, _)| known == order) {
            self.model = None;
        }
    }
}

struct HistoryPolicyResolver(mpsc::UnboundedSender<(String, Option<SettingValueId>)>);

impl WarmPolicyResolver for HistoryPolicyResolver {
    fn resolve_policy(
        &self,
        target: SessionRef,
        _harness: WarmHarness,
        confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'_> {
        self.0
            .send((String::from(target.session_id), confirmed_model))
            .expect("history keeps its policy receiver");
        Box::pin(std::future::ready(WarmPolicyLookup::Resolved(
            ResolvedSessionWarmPolicy {
                cadence: Some(cadence(2, 1)),
                scope: None,
            },
        )))
    }
}

fn observe_history_turn(
    warm: &ProviderCacheWarmRuntime,
    session: &str,
    run: WarmRun,
    action: WarmHistoryAction,
) {
    if matches!(
        action,
        WarmHistoryAction::TurnStarted | WarmHistoryAction::RealTurn
    ) {
        warm.observe_live_event(
            session,
            run,
            &SessionEvent::TurnStarted {
                turn_id: "history-turn".to_owned(),
                input_id: InputId::new("history-input").expect("input ID"),
            },
        );
    }
    if matches!(
        action,
        WarmHistoryAction::TurnEnded | WarmHistoryAction::RealTurn
    ) {
        warm.observe_live_event(
            session,
            run,
            &SessionEvent::TurnEnded {
                turn_id: "history-turn".to_owned(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            },
        );
    }
}

fn history_settings(model: Option<&str>) -> BTreeMap<ProviderSettingKind, SettingEvidence> {
    BTreeMap::from([(
        ProviderSettingKind::Model,
        SettingEvidence {
            value: model.map_or(ObservedSetting::Unknown, |model| {
                ObservedSetting::Confirmed(SettingValueId(model.to_owned()))
            }),
            cause: None,
        },
    )])
}

#[test]
fn out_of_order_warm_run_histories_preserve_live_run_and_confirmed_model() {
    const SEED: u64 = 0x5a12;
    let mut reach = ReachTracker::new(&[
        "earlier owner with higher generation",
        "earlier generation of same owner",
        "new run begun by settings",
        "new run without model preserves previous entry",
        "same-run settings clear",
        "same-run forget",
        "stale unload",
        "unload before first observation",
        "newer unload retires previous run",
        "settings for an unloaded run",
        "delayed event after unload",
        "equal order key from a different owner",
        "stale turn with armed timer",
        "policy notice with live lookup",
        "due timer for newest run",
    ]);
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("history runtime");
    hegel::Hegel::new(|case| {
        let session_count = case.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let steps = case.draw(
            gs::vecs(gs::tuples!(
                gs::integers::<usize>().max_value(session_count - 1),
                gs::integers::<u64>().min_value(1).max_value(3),
                gs::integers::<u64>().min_value(1).max_value(2),
                gs::sampled_from(vec![
                    WarmHistoryAction::Settings(Some("model-a")),
                    WarmHistoryAction::Settings(Some("model-b")),
                    WarmHistoryAction::Settings(None),
                    WarmHistoryAction::Forget,
                    WarmHistoryAction::TurnStarted,
                    WarmHistoryAction::TurnEnded,
                    WarmHistoryAction::RealTurn,
                    WarmHistoryAction::Unloaded,
                    WarmHistoryAction::ConflictingOwner,
                    WarmHistoryAction::Notice,
                    WarmHistoryAction::Advance,
                ]),
            ))
            .min_size(24)
            .max_size(64),
        );
        tokio.block_on(check_warm_history(session_count, steps, &mut reach));
    })
    .settings(hegel::Settings::new().test_cases(200).seed(Some(SEED)))
    .run();
    eprintln!("WarmRun seed {SEED:#x}, histories 200; reach: {reach:?}");
    reach.assert_all_reached();
}

async fn check_warm_history(
    session_count: usize,
    steps: Vec<(usize, u64, u64, WarmHistoryAction)>,
    reach: &mut ReachTracker,
) {
    let mut harness = harness();
    let (queries, mut observed_queries) = mpsc::unbounded_channel();
    harness
        .warm
        .install_policy_resolver(Arc::new(HistoryPolicyResolver(queries)));
    let sessions: Vec<_> = (0..session_count)
        .map(|index| format!("history-session-{index}"))
        .collect();
    let mut expected: Vec<_> = sessions
        .iter()
        .map(|_| ExpectedSessionRun::default())
        .collect();
    let mut current_tasks = HashSet::new();
    let mut reached = Vec::new();
    for (index, owner_seq, generation, action) in steps {
        let session = &sessions[index];
        let oracle = &mut expected[index];
        let order = (owner_seq, generation);
        let run = ordered_run(order);
        let admitted = oracle.admits(order);
        let mut stale_timer = None;
        match action {
            WarmHistoryAction::Settings(model) => {
                if admitted {
                    if oracle.live.is_some_and(|live| order > live) {
                        reached.push("new run begun by settings");
                        if model.is_none() && oracle.model.is_some() {
                            reached.push("new run without model preserves previous entry");
                        }
                    }
                    oracle.live = Some(order);
                    oracle.unloaded = None;
                    if let Some(model) = model {
                        oracle.model = Some((order, model));
                    } else if oracle.model.is_some_and(|(known, _)| known == order) {
                        reached.push("same-run settings clear");
                        oracle.forget(order);
                    }
                } else if let Some((current_owner, current_gen)) = oracle.live {
                    if owner_seq < current_owner && generation > current_gen {
                        reached.push("earlier owner with higher generation");
                    }
                    if owner_seq == current_owner && generation < current_gen {
                        reached.push("earlier generation of same owner");
                    }
                } else if oracle.unloaded == Some(order) {
                    reached.push("settings for an unloaded run");
                }
                harness
                    .warm
                    .observe_session_settings(session, run, &history_settings(model));
            }
            WarmHistoryAction::Forget => {
                if oracle.model.is_some_and(|(known, _)| known == order) {
                    reached.push("same-run forget");
                }
                oracle.forget(order);
                harness.warm.forget_session_model_for_run(session, run);
            }
            WarmHistoryAction::TurnStarted
            | WarmHistoryAction::TurnEnded
            | WarmHistoryAction::RealTurn => {
                if admitted {
                    oracle.live = Some(order);
                    oracle.unloaded = None;
                } else {
                    if oracle.unloaded.is_some() {
                        reached.push("delayed event after unload");
                    }
                    stale_timer =
                        history_cell(&harness, session).and_then(|cell| lock(&cell).timer.clone());
                }
                observe_history_turn(&harness.warm, session, run, action);
            }
            WarmHistoryAction::Unloaded => {
                if admitted {
                    if oracle.live.is_some_and(|live| live < order) {
                        reached.push("newer unload retires previous run");
                    } else if oracle.live.is_none() && oracle.unloaded.is_none() {
                        reached.push("unload before first observation");
                    }
                    oracle.live = None;
                    oracle.unloaded = Some(order);
                } else if oracle.live.is_some_and(|live| live > order) {
                    reached.push("stale unload");
                }
                oracle.forget(order);
                unload_history_session(&harness, session, run);
            }
            WarmHistoryAction::ConflictingOwner => {
                if let Some(live) = oracle.live {
                    let conflicting = WarmRun {
                        owner: ordered_run((0, 1)).owner,
                        ..ordered_run(live)
                    };
                    stale_timer =
                        history_cell(&harness, session).and_then(|cell| lock(&cell).timer.clone());
                    harness.warm.observe_session_settings(
                        session,
                        conflicting,
                        &history_settings(Some("conflicting-model")),
                    );
                    observe_history_turn(
                        &harness.warm,
                        session,
                        conflicting,
                        WarmHistoryAction::RealTurn,
                    );
                    unload_history_session(&harness, session, conflicting);
                    reached.push("equal order key from a different owner");
                }
            }
            WarmHistoryAction::Notice => harness.warm.notify_policy_changed(&WarmChangeNotice {
                harness: WarmHarness::Claude,
                scope: WarmChangeScope::Session(session.clone()),
            }),
            WarmHistoryAction::Advance => harness.clock.advance(Duration::from_secs(1)).unwrap(),
        }
        if let Some(timer) = stale_timer {
            reached.push("stale turn with armed timer");
            assert!(
                !timer.is_cancelled(),
                "{session} {order:?}: stale turn cancelled the live timer"
            );
        }
        join_history_policy_tasks(&harness, &mut current_tasks).await;
        while let Ok((target, asked_model)) = observed_queries.try_recv() {
            if matches!(action, WarmHistoryAction::Notice) {
                reached.push("policy notice with live lookup");
            }
            let target_index = sessions
                .iter()
                .position(|id| *id == target)
                .expect("known session");
            let target = &expected[target_index];
            let expected_model = target
                .model
                .filter(|(known, _)| target.live == Some(*known));
            assert_eq!(
                asked_model.map(|model| model.0),
                expected_model.map(|(_, model)| model.to_owned())
            );
        }
        for (id, target) in sessions.iter().zip(&expected) {
            let actual_run = history_cell(&harness, id).map(|cell| lock(&cell).run);
            assert_eq!(
                actual_run,
                target.live.map(ordered_run),
                "{id} after {session} {action:?} {order:?}"
            );
            assert_eq!(
                harness.warm.session_models().model_for_local_session(id),
                target
                    .model
                    .map(|(_, model)| SettingValueId(model.to_owned())),
                "{id} after {session} {action:?} {order:?}",
            );
        }
        for label in reached.drain(..) {
            reach.mark(label);
        }
    }

    // Isolate a final due-timer probe after the generated history. The run with no
    // confirmed model must ask for harness policy even if an older entry remains.
    for (session, oracle) in sessions.iter().zip(&expected) {
        if let Some(live) = oracle.live {
            unload_history_session(&harness, session, ordered_run(live));
        }
    }
    let session = &sessions[0];
    let next = ordered_run((4, 1));
    harness
        .warm
        .observe_session_settings(session, next, &history_settings(None));
    observe_history_turn(&harness.warm, session, next, WarmHistoryAction::RealTurn);
    join_history_policy_tasks(&harness, &mut current_tasks).await;
    assert_eq!(
        observed_queries
            .try_recv()
            .expect("new run asks for policy"),
        (session.clone(), None)
    );
    assert!(history_cell(&harness, session).is_some_and(|cell| lock(&cell).timer.is_some()));
    harness.clock.advance(Duration::from_secs(120)).unwrap();
    let (target, submitted_run, _) = harness
        .sent
        .recv()
        .await
        .expect("the newest run sends a warm prompt");
    assert_eq!(String::from(target.session_id), *session);
    assert_eq!(submitted_run, next);
    assert_eq!(
        observed_queries
            .try_recv()
            .expect("the fire timer rechecks policy"),
        (session.clone(), None)
    );
    harness.warm.shutdown().await;
    assert_eq!(harness.attempts(), 1);
    reach.mark("due timer for newest run");
}

fn unload_history_session(harness: &Harness, session: &str, run: WarmRun) {
    harness.warm.observe_live_event(
        session,
        run,
        &SessionEvent::StateChanged {
            state: SessionState::Unloaded,
        },
    );
    harness.warm.forget_session_model_for_run(session, run);
}

fn history_cell(harness: &Harness, session: &str) -> Option<Arc<StdMutex<SessionWarmCell>>> {
    lock(&harness.warm.inner.sessions)
        .sessions
        .get(session)
        .cloned()
}

async fn join_history_policy_tasks(harness: &Harness, known_timers: &mut HashSet<tokio::task::Id>) {
    // A managed observation starts policy tasks synchronously. These use an immediate
    // resolver and settle before further observations. Only settled policy tasks arm timers.
    // Generated clock steps total at most 64s, so a two-minute timer cannot fire here.
    let tasks: Vec<_> = lock(&harness.warm.inner.tasks)
        .extract_if(.., |task| !known_timers.contains(&task.id()))
        .collect();
    for task in tasks {
        task.await.expect("history policy task completed");
    }
    *known_timers = lock(&harness.warm.inner.tasks)
        .iter()
        .map(JoinHandle::id)
        .collect();
}

struct HeldRunPolicyLookup {
    model: Option<SettingValueId>,
    answer: oneshot::Sender<WarmPolicyLookup>,
}

struct HeldRunPolicyResolver(mpsc::UnboundedSender<HeldRunPolicyLookup>);

impl WarmPolicyResolver for HeldRunPolicyResolver {
    fn resolve_policy(
        &self,
        _target: SessionRef,
        _harness: WarmHarness,
        model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'_> {
        let (answer, reply) = oneshot::channel();
        self.0
            .send(HeldRunPolicyLookup { model, answer })
            .expect("test owns the policy receiver");
        Box::pin(async move { reply.await.expect("test answers the policy lookup") })
    }
}

#[tokio::test]
async fn prior_run_policy_reply_cannot_arm_the_new_run() {
    const SESSION: &str = "session-replacing-warm-owner";
    let mut harness = harness();
    let (lookup_tx, mut lookups) = mpsc::unbounded_channel();
    harness
        .warm
        .install_policy_resolver(Arc::new(HeldRunPolicyResolver(lookup_tx)));
    let old = ordered_run((1, 2));
    let new = ordered_run((2, 1));
    harness
        .warm
        .observe_session_settings(SESSION, old, &history_settings(Some("old-model")));
    observe_history_turn(&harness.warm, SESSION, old, WarmHistoryAction::RealTurn);

    let old_lookup = lookups.recv().await.expect("old run reaches policy");
    assert_eq!(
        old_lookup.model,
        Some(SettingValueId("old-model".to_owned()))
    );
    let enabled = WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
        cadence: Some(cadence(2, 1)),
        scope: None,
    });

    harness
        .warm
        .observe_session_settings(SESSION, new, &history_settings(Some("new-model")));
    // On the current-thread runtime, the late reply and cancellation become ready
    // before the worker polls again.
    old_lookup
        .answer
        .send(enabled.clone())
        .expect("release old policy reply");
    let mut known_timers = HashSet::new();
    join_history_policy_tasks(&harness, &mut known_timers).await;
    let cell = history_cell(&harness, SESSION).expect("new run has a cell");
    assert_eq!(lock(&cell).run, new);
    assert!(lock(&cell).timer.is_none(), "old reply armed the new run");

    observe_history_turn(&harness.warm, SESSION, new, WarmHistoryAction::RealTurn);
    let new_lookup = lookups.recv().await.expect("new turn reaches policy");
    assert_eq!(
        new_lookup.model,
        Some(SettingValueId("new-model".to_owned()))
    );
    new_lookup
        .answer
        .send(enabled.clone())
        .expect("resolve new turn's policy");
    join_history_policy_tasks(&harness, &mut known_timers).await;
    harness.clock.advance(Duration::from_secs(120)).unwrap();
    let fire_lookup = lookups.recv().await.expect("new timer rechecks policy");
    assert_eq!(
        fire_lookup.model,
        Some(SettingValueId("new-model".to_owned()))
    );
    fire_lookup
        .answer
        .send(enabled)
        .expect("authorize the new run's warm prompt");
    let (_, submitted_run, _) = harness.sent.recv().await.expect("new run warms");
    assert_eq!(submitted_run, new);
    assert_eq!(harness.attempts(), 1);
    harness.warm.shutdown().await;
}
