//! Fixed-seed multi-account histories and exact schedules for contested replacements.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "A missing fixture account, control signal, or admitted operation must fail the test."
)]

use central_engine_test_support::reach::ReachTracker;
use codex_router_antigravity_pool::profile_lock::lock_file;
use collaboration_protocol::SessionRef;
use hegel::generators as gs;
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use std::{
    fs::TryLockError,
    sync::{Arc, Barrier, Mutex},
    time::Duration,
};
use switchboard_message_custody::wake_handover::WakeHandoverOutcome;
use tokio::sync::oneshot;

const SEED: u64 = 0xa676;
const GEMINI: &str = "gemini-4-neon";
const OPUS: &str = "claude-opus";

fn sid(target: &SessionRef) -> String {
    String::from(target.session_id.clone())
}

async fn drain(supervisor: &codex_router_host::ExternalProviderSupervisor) {
    supervisor.drain_fixture_operation_tasks().await;
}

macro_rules! start_history {
    ($count:expr, $retired:expr) => {{
        let root = tempfile::tempdir().expect("mock Host root");
        let history = codex_router_host::ExternalProviderSupervisor::cache_warm_history_for_test(
            root.path().to_owned(),
            $count,
            $retired,
            |wire, child, policy, sink, clock| {
                Box::pin(
                    acp_client_runtime::AgentSessionClient::initialize_in_process(
                        wire,
                        child,
                        policy,
                        sink,
                        Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
                        clock,
                    ),
                )
            },
        )
        .await;
        (root, history)
    }};
}

#[tokio::test]
async fn wake_after_reauth_replaces_stale_door_and_does_not_starve() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    let account = history.accounts[0];
    let run = history.load(&target).await;
    let (old_revision, old_epoch) = history
        .pool
        .passive_live_door(account)
        .expect("initial door");
    history.reauth(account).await;
    history.assert_passive(&target, run).await;

    let wake = history.wake_request(&target);
    assert_eq!(
        history.host.wake(&wake).await,
        Some(Ok(WakeHandoverOutcome::Deferred))
    );
    let (new_revision, new_epoch) = history
        .pool
        .passive_live_door(account)
        .expect("wake started the new door");
    assert_eq!(new_revision, old_revision + 2);
    assert!(new_epoch.0 > old_epoch.0);
    assert_eq!(
        history.host.models.model_for_local_session(&sid(&target)),
        None
    );
    assert_eq!(history.host.wake(&wake).await, None);
    history.assert_passive(&target, run).await;

    let restored = history.load(&target).await;
    assert!(restored.owner_seq > run.owner_seq);
    history.prompt(&target, false).await;
    assert!(matches!(
        history.host.wake(&history.wake_request(&target)).await,
        Some(Ok(WakeHandoverOutcome::Accepted { .. }))
    ));
    drain(&history.host.supervisor).await;
    history.host.shutdown().await;
}

#[tokio::test]
async fn caller_drop_during_paused_replacement_keeps_lease_and_finishes() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    let account = history.accounts[0];
    let run = history.load(&target).await;
    history.reauth(account).await;

    let started = history.host.pause_next_child_start();
    let mut caller = Box::pin(history.host.fence_dispatch(&target));
    let child = tokio::select! {
        started = started => started.expect("replacement reached the start barrier"),
        _ = &mut caller => panic!("dispatch finished before the child could start"),
    };
    drop(caller);
    assert_eq!(child.account, account);
    let exclusive = lock_file(&history.root, account).expect("reauth profile lock");
    assert!(
        matches!(exclusive.try_lock(), Err(TryLockError::WouldBlock)),
        "M13: dropped caller must not free the profile for reauth"
    );
    history.assert_passive(&target, run).await;

    child.release.send(()).expect("release child start");
    assert!(history.host.fence_dispatch(&target).await);
    assert_eq!(
        history
            .pool
            .passive_live_door(account)
            .expect("live after caller drop")
            .1,
        child.epoch
    );
    exclusive
        .try_lock()
        .expect("reauth can proceed after replacement completes");
    drop(exclusive);
    history.load(&target).await;
    history.prompt(&target, false).await;
    history.host.shutdown().await;
}

#[tokio::test]
async fn early_child_exit_during_paused_replacement_retires_instead_of_publishing_live() {
    let (_root, mut history) = start_history!(2, false);
    let target = history.target(0);
    let account = history.accounts[0];
    history.load(&target).await;
    history.reauth(account).await;
    let started = history.host.pause_next_child_start();
    let mut dispatcher = Box::pin(history.host.fence_dispatch(&target));
    let child = tokio::select! {
        started = started => started.expect("replacement reached the start barrier"),
        _ = &mut dispatcher => panic!("dispatch finished before the child could start"),
    };
    history.host.on_started_child_exit(account, child.epoch);
    child.release.send(()).expect("release child start");
    assert!(!dispatcher.await, "M10: exited child cannot be published");
    assert!(history.pool.runtime_retired(account));
    assert!(history.host.table().get(account).is_none());
    assert!(history.host.schedule_is_active(&target));
    history.host.shutdown().await;
}

#[tokio::test]
async fn hook_install_and_publish_serialize_at_table_pauses() {
    let (_root, mut history) = start_history!(2, false);
    let account = history.accounts[0];
    let target = history.target(0);
    history.load(&target).await;
    history.reauth(account).await;

    let (arrived, arrival) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let gate = Mutex::new(Some((arrived, released)));
    history
        .host
        .table()
        .set_pause_after_start_before_publish(Arc::new(move || {
            let gate = gate.lock().expect("publish gate").take();
            Box::pin(async move {
                if let Some((arrived, released)) = gate {
                    arrived.send(()).expect("announce publication");
                    released.await.expect("release publication");
                }
            })
        }));

    let spawns = history.host.spawn_count();
    let mut first = Box::pin(history.host.fence_dispatch(&target));
    tokio::select! {
        arrived = arrival => arrived.expect("paused publish"),
        _ = &mut first => panic!("dispatch did not pause at publication"),
    }
    let roots = vec![history.root.join("late-work-root")];
    history.host.set_work_roots(roots.clone());
    let mut secondary = history.host.observe_owners();
    history.host.attach_approval_probe();
    let mut second = Box::pin(history.host.fence_dispatch(&target));
    std::future::poll_fn(|context| {
        assert!(std::future::Future::poll(second.as_mut(), context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    release.send(()).expect("release publish");
    let (first, second) = tokio::join!(first, second);
    assert!(first && second);
    assert_eq!(
        history.host.spawn_count(),
        spawns + 1,
        "both dispatchers reuse the replacement"
    );
    assert_eq!(history.host.work_roots(), roots);
    assert!(
        history.host.received_approval_hook(account),
        "M6a: new door has the approval hook"
    );
    let restored = history.load(&target).await;
    assert!(
        secondary
            .try_recv()
            .is_ok_and(|seen| seen.owner_seq == restored.owner_seq),
        "M6a: replacement receives observer installed during the publish pause"
    );

    history.reauth(account).await;
    let (arrived, arrival) = oneshot::channel();
    let gate = Mutex::new(Some(arrived));
    let barrier = Arc::new(Barrier::new(2));
    let park = barrier.clone();
    history
        .host
        .table()
        .set_pause_between_record_and_fanout(Arc::new(move || {
            if let Some(arrived) = gate.lock().expect("install gate").take() {
                arrived.send(()).expect("announce hook installer");
                park.wait();
            }
        }));
    let supervisor = history.host.supervisor.clone();
    let endpoint = history.endpoint.clone();
    let installer =
        std::thread::spawn(move || supervisor.observe_cache_warm_test_owners(&endpoint));
    arrival.await.expect("installer reached its seam");
    let replaced = history.host.fence_dispatch(&target).await;
    barrier.wait();
    let mut observer = installer.join().expect("hook installer joined");
    assert!(replaced);
    let restored = history.load(&target).await;
    assert!(
        std::iter::from_fn(|| observer.try_recv().ok())
            .any(|seen| seen.owner_seq == restored.owner_seq),
        "M6b: publication raced with the hook installer and the new door got the hook"
    );
    history.host.shutdown().await;
}

#[derive(Debug)]
enum Action {
    Create,
    RealPrompt { hold: bool },
    Release,
    Advance(u8),
    Reauth { fail: bool },
    Exit,
    Wake,
    Policy { disabled: bool },
    Model { opus: bool },
    LateRoots,
    LateObserver,
    ReloadOrClose { close: bool },
    Schedule,
}

fn draw(case: &hegel::TestCase) -> Action {
    let flag = || case.draw(gs::booleans());
    match case.draw(gs::integers::<u8>().max_value(12)) {
        0 => Action::Create,
        1 => Action::RealPrompt { hold: flag() },
        2 => Action::Release,
        3 => Action::Advance(case.draw(gs::integers::<u8>().min_value(1).max_value(26))),
        4 => Action::Reauth { fail: flag() },
        5 => Action::Exit,
        6 => Action::Wake,
        7 => Action::Policy { disabled: flag() },
        8 => Action::Model { opus: flag() },
        9 => Action::LateRoots,
        10 => Action::LateObserver,
        11 => Action::ReloadOrClose { close: flag() },
        _ => Action::Schedule,
    }
}

async fn generated_history(count: usize, actions: Vec<(usize, Action)>, reach: &mut ReachTracker) {
    let (_root, mut history) = start_history!(count, true);

    let boot_root = history.root.join("boot-root");
    history.host.set_work_roots(vec![boot_root]);
    history.host.attach_approval_probe();
    let mut last_runs = Vec::with_capacity(count);
    for index in 0..history.accounts.len() {
        let account = history.accounts[index];
        let target = history.target(index);
        if index == history.accounts.len() - 1 {
            assert!(history.pool.runtime_retired(account), "I9: boot retired");
            history.reauth(account).await;
        }
        last_runs.push(history.load(&target).await);
        assert!(
            history.host.received_approval_hook(account),
            "I9: revival inherits endpoint hooks"
        );
        history.warm(&target).await;
    }

    let first = history.target(0);
    let second = history.target(1);
    let first_account = history.accounts[0];
    let old_door = history
        .pool
        .passive_live_door(first_account)
        .expect("initial first door");
    history.host.remember_requested_mode(&first, "auto");
    history.prime(&first).await;
    history.reauth(first_account).await;
    assert_eq!(
        history.host.wake(&history.wake_request(&first)).await,
        Some(Ok(WakeHandoverOutcome::Deferred)),
        "I10: wake makes progress"
    );
    let new_door = history
        .pool
        .passive_live_door(first_account)
        .expect("wake started replacement");
    assert!(new_door.0 > old_door.0 && new_door.1.0 > old_door.1.0);
    assert!(
        history.host.schedule_is_active(&first),
        "I3: replacement keeps schedule"
    );
    assert_eq!(
        history.host.models.model_for_local_session(&sid(&first)),
        None,
        "I5: replacement flushed ledger"
    );
    let roots = vec![history.root.join("new-root")];
    history.host.set_work_roots(roots.clone());
    assert_eq!(history.host.work_roots(), roots, "I4: updated roots");
    assert_eq!(
        history.host.inspected_mode(&first).await.as_deref(),
        Some("auto"),
        "I4: inspection lost requested mode on replacement"
    );
    history.assert_suppressed(&first, &second, true).await;
    drain(&history.host.supervisor).await;
    last_runs[0] = history.load(&first).await;
    history.warm(&first).await;

    // Two different suppression mechanisms are exercised before generated policy changes.
    history.prime(&first).await;
    let hold = history.prompt(&first, true).await;
    history
        .owner_when(&first, |observation| {
            observation.snapshot.foreground.is_some()
        })
        .await;
    history.assert_suppressed(&first, &second, true).await;
    history.host.release_turn(&first);
    history.settled(hold).await;
    drain(&history.host.supervisor).await;
    history.disable_session(&first, true);
    history.prompt(&first, false).await;
    history.assert_suppressed(&first, &second, false).await;
    drain(&history.host.supervisor).await;
    history.disable_session(&first, false);
    history.disable_opus();
    history.set_model(&first, OPUS).await;
    history.prompt(&first, false).await;
    history.assert_suppressed(&first, &second, false).await;
    drain(&history.host.supervisor).await;
    history.set_model(&first, GEMINI).await;

    history.exit(first_account).await;
    assert!(
        history.host.schedule_is_active(&first),
        "I3: exit keeps schedule"
    );
    history.assert_suppressed(&first, &second, true).await;
    drain(&history.host.supervisor).await;
    history.reauth(first_account).await;
    last_runs[0] = history.load(&first).await;

    let models = Arc::clone(&history.host.models);
    let mut held = None;
    let mut created = Vec::new();
    let mut roots = history.host.work_roots();
    let mut actions = actions.into_iter().peekable();
    while let Some((index, action)) = actions.next() {
        let target = history.target(index);
        let account = history.accounts[index];
        let current_model = || models.model_for_local_session(&sid(&target));
        let supervisor = &history.host.supervisor;
        let is_live = supervisor
            .owner_session_snapshot_for_test(&target)
            .is_some_and(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::Live { .. }));
        let mut reached = None;
        match action {
            Action::Create if held.is_none() && !history.pool.is_endpoint_retired() => {
                created.push(history.create().await);
                reached = Some("create");
            }
            Action::RealPrompt { hold } if held.is_none() && is_live => {
                let operation = history.prompt(&target, hold).await;
                if hold {
                    held = Some((target.clone(), operation));
                }
                reached = Some(if hold { "prompt_hold" } else { "prompt_idle" });
            }
            Action::Release => {
                if let Some((target, operation)) = held.take() {
                    history.host.release_turn(&target);
                    history.settled(operation).await;
                    reached = Some("release_busy");
                }
            }
            Action::Advance(minutes) => {
                let elapsed = Duration::from_secs(u64::from(minutes) * 60);
                history.clock.advance(elapsed).expect("manual advance");
                reached = Some("advance");
            }
            Action::Reauth { fail } if held.is_none() && !history.pool.is_endpoint_retired() => {
                drain(supervisor).await;
                history.reauth(account).await;
                if fail {
                    history.host.fail_next_child_start(account);
                }
                assert_eq!(history.host.fence_dispatch(&target).await, !fail);
                assert_eq!(current_model(), None, "I5: reauth");
                if fail {
                    assert!(history.pool.runtime_retired(account));
                    history.assert_passive(&target, last_runs[index]).await;
                    reached = Some("reauth_fail_retires");
                } else {
                    // Let a generated reload on this account exercise the unloaded door.
                    if !matches!(actions.peek(), Some((next, Action::ReloadOrClose { close: false })) if *next == index)
                    {
                        last_runs[index] = history.load(&target).await;
                    }
                    reached = Some("reauth_ok");
                }
                for created in &created {
                    assert_eq!(
                        history.host.requested_mode(created).as_deref(),
                        Some("auto"),
                        "I4/M5 requested mode survives replacement"
                    );
                }
            }
            Action::Exit if held.is_none() && history.pool.passive_live_door(account).is_ok() => {
                history.exit(account).await;
                assert_eq!(current_model(), None, "I5: exit");
                history.assert_passive(&target, last_runs[index]).await;
                reached = Some("exit_live");
            }
            Action::Wake if held.is_none() => {
                let answer = history.host.wake(&history.wake_request(&target)).await;
                assert!(matches!(
                    answer,
                    None | Some(Ok(
                        WakeHandoverOutcome::Accepted { .. } | WakeHandoverOutcome::Deferred
                    ))
                ));
                drain(supervisor).await;
                reached = Some("wake");
            }
            Action::Policy { disabled } => {
                history.disable_session(&target, disabled);
                reached = Some("policy_toggle");
            }
            Action::Model { opus } if held.is_none() && is_live => {
                let expected = if opus { OPUS } else { GEMINI };
                if current_model().is_some_and(|model| model.0 != expected) {
                    history.set_model(&target, expected).await;
                    reached = Some("model_switch");
                }
            }
            Action::LateRoots => {
                roots = vec![history.root.join(format!("later-root-{index}"))];
                history.host.set_work_roots(roots.clone());
                reached = Some("late_roots");
            }
            Action::LateObserver => {
                let _secondary = history.host.observe_owners();
                reached = Some("late_observer");
            }
            Action::ReloadOrClose { close: true } if held.is_none() => {
                if let Some(target) = created.pop()
                    && supervisor
                        .owner_session_snapshot_for_test(&target)
                        .is_some()
                {
                    history.close(&target).await;
                    reached = Some("close_created");
                }
            }
            Action::ReloadOrClose { close: false }
                if held.is_none() && !is_live && !history.pool.runtime_retired(account) =>
            {
                last_runs[index] = history.load(&target).await;
                reached = Some("reload_unloaded");
            }
            _ => {}
        }
        while let Ok(frame) = history.host.provider_frames.try_recv() {
            history.check_frame(&frame);
        }
        assert_eq!(history.host.work_roots(), roots, "I4/M4: latest work roots");
        assert_eq!(
            history.host.schedule_is_active(&target),
            !history.pool.is_endpoint_retired(),
            "I3/M3: active iff pool not retired"
        );
        if let Some(label) = reached {
            reach.mark(label);
        }
    }
    if let Some((target, operation)) = held {
        history.host.release_turn(&target);
        history.settled(operation).await;
    }

    history.host.shutdown().await;
}

#[test]
fn multi_account_cache_warm_histories() {
    eprintln!("multi-account cache warm seed {SEED:#x}");
    let mut reach = ReachTracker::new(&[
        "create",
        "prompt_idle",
        "prompt_hold",
        "release_busy",
        "advance",
        "reauth_ok",
        "reauth_fail_retires",
        "exit_live",
        "wake",
        "policy_toggle",
        "model_switch",
        "late_roots",
        "late_observer",
        "close_created",
        "reload_unloaded",
    ]);
    hegel::Hegel::new(|case| {
        let accounts = case.draw(gs::integers::<usize>().min_value(3).max_value(4));
        let steps = case.draw(gs::integers::<usize>().min_value(25).max_value(45));
        let mut actions = Vec::with_capacity(steps);
        while actions.len() < steps {
            let index = case.draw(gs::integers::<usize>().max_value(accounts - 1));
            let action = draw(&case);
            let pair_reload =
                matches!(action, Action::Reauth { fail: false }) && case.draw(gs::booleans());
            actions.push((index, action));
            if pair_reload && actions.len() < steps {
                actions.push((index, Action::ReloadOrClose { close: false }));
            }
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("history runtime")
            .block_on(generated_history(accounts, actions, &mut reach));
    })
    .settings(
        hegel::Settings::new()
            .test_cases(64)
            .seed(Some(SEED))
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

#[tokio::test]
async fn final_store_receipt_releases_the_profile_even_while_the_result_is_retained() {
    let (_root, history) = start_history!(2, false);
    let account = history.accounts[0];
    let settle = history
        .host
        .hold_final_store_receipt(&history.target(0), account)
        .await;
    let writer = lock_file(&history.root, account).expect("reauth lock");
    assert!(matches!(writer.try_lock(), Err(TryLockError::WouldBlock)));
    settle();
    writer.try_lock().expect("no lease after final store write");
    drop(writer);
    history.host.shutdown().await;
}
