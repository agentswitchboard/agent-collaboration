use super::{
    Arc, HeldStep, Mutex, Rig, SessionLogEventPayload, WaitingState, Watches, enqueue, fall_behind,
    mpsc, pending_wakes, save_title, turn, workspace,
};
use switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL;
#[tokio::test]
async fn recording_wake_before_outside_stop_event_parks_the_queue() {
    let rig = Rig::open().await;
    let session = rig.add_session("wake-first", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("outside"));
    let id = enqueue(&rig, &session, "wait").await;
    fall_behind(&rig, &session).await;
    rig.service.dispatch_waiting(&session.key).await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside");
    save_title(&rig, &session).await.expect("repaired");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let watches = Watches::start(&rig);
    for _ in 0..1000 {
        if rig
            .waiting(&session)
            .await
            .iter()
            .all(|entry| entry.state == WaitingState::Paused)
        {
            break;
        }
    }
    watches.close().await;
    let held = rig.waiting(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(matches!(held.as_slice(), [e] if e.state == WaitingState::Paused && e.version == 2));
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.waiting(&session).await, held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn turn_ending_while_the_watch_checks_for_a_log_runs_the_next_prompt() {
    let (signal, subscribed) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    let rig = Rig::open_with_steps(Arc::new(HeldStep {
        step: switchboard_session_command_service::CommandStep::TurnEndSubscribed,
        reached: Mutex::new(Some(signal)),
        resume: Mutex::new(resume),
    }))
    .await;
    let session = rig.add_session("watch", Some(&workspace(1))).await;
    let busy = turn("busy");
    rig.agent.begin_turn(busy.clone());
    let started = rig
        .writer
        .new_event(SessionLogEventPayload::TurnStarted { turn_id: busy });
    rig.writer
        .commit_events(session.key.clone(), None, vec![started])
        .await
        .expect("start");
    let first = enqueue(&rig, &session, "first").await;
    let second = enqueue(&rig, &session, "second").await;
    let watches = Watches::start(&rig);
    watches.sender.watch(&session.key);
    subscribed.await.expect("watch subscribed");
    let ended = rig.agent.end_turn().expect("busy turn");
    let end = rig.writer.new_event(SessionLogEventPayload::TurnEnded {
        turn_id: ended.clone(),
        outcome: switchboard_session_log::TurnEndOutcome::Ended,
    });
    rig.writer
        .commit_events(session.key.clone(), None, vec![end])
        .await
        .expect("end");
    assert_eq!(rig.agent.prompt_calls_for(&first), 0);
    release.send(()).expect("allow head read");
    for _ in 0..1000 {
        if rig.waiting(&session).await.len() == 1 {
            break;
        }
    }
    watches.close().await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    rig.service.turn_ended(&session.key, &ended).await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&second), 0);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(),[row] if row.request_id.as_str()==second.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_after_an_unseen_close_wakes_the_same_dispatch_pass() {
    use switchboard_session_command_service::{
        CommandAgentPort, CommandStep, ControlOutcome, SessionControl,
    };

    let (signal, paused) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    let rig = Rig::open_with_steps(Arc::new(HeldStep {
        step: CommandStep::QueueChangeFlushed,
        reached: Mutex::new(Some(signal)),
        resume: Mutex::new(resume),
    }))
    .await;
    let session = rig
        .add_session("recovered-close", Some(&workspace(1)))
        .await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "stay paused").await;
    for change in [SessionControl::Close, SessionControl::Reopen] {
        assert_eq!(
            rig.agent.save_control(&session.key, change).await,
            ControlOutcome::Saved
        );
    }
    rig.agent.set_loaded(true);
    let service = rig.service.clone();
    let key = session.key.clone();
    let mut pass = tokio::spawn(async move { service.dispatch_waiting(&key).await });
    tokio::select! {
        result = &mut pass => panic!("missed closure pause {result:?}"),
        reached = paused => reached.expect("closure pause committed"),
    }
    let before = rig.waiting(&session).await;
    assert!(
        matches!(before.as_slice(), [entry] if entry.state == WaitingState::Paused && entry.version == 2)
    );
    fall_behind(&rig, &session).await;
    release.send(()).expect("finish the pass");
    pass.await.expect("dispatch returned");

    save_title(&rig, &session).await.expect("recovered");
    assert_eq!(
        pending_wakes(&rig).await,
        std::slice::from_ref(&session.key)
    );
    let next_read = rig.agent.hold_next_live_state();
    let watches = Watches::start(&rig);
    next_read.arrived().await;
    next_read.release();
    watches.close().await;
    assert_eq!(rig.waiting(&session).await, before);
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(pending_wakes(&rig).await.is_empty());
}

#[tokio::test]
async fn a_directory_commit_settles_a_pending_ending_without_a_log_write() {
    use switchboard_session_payloads::CommandRefusalCode as Code;
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("settling", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "keep").await;
    rig.agent.refuse_new_work(Code::RecordingBehind);
    let head = rig.newest(&session).await;
    rig.end_turn(&session).await;
    assert_eq!(head, rig.newest(&session).await);
    rig.agent.refuse_new_work(Code::SessionEnded);
    rig.directory.record_changed();
    while !rig.waiting(&session).await.is_empty() {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt")
            .refusal,
        Some(Code::SessionEnded)
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    watches.close().await;
}

#[tokio::test]
async fn a_body_read_failure_retries_on_the_live_listener() {
    let rig = Rig::open().await;
    let watches = Watches::start(&rig);
    let session = rig.add_session("unreadable", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let sender =
        crate::support::command_rig::driver(crate::support::command_rig::person(1), &workspace(1));
    let body = super::super::two_kib_body(7);
    let (id, _) = super::super::stage(&rig, &sender, &session, &body).await;
    super::super::alter_log(
        &rig,
        "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO hidden_size",
    )
    .await;
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    let head = rig.newest(&session).await;
    for _ in 0..4 {
        rig.clock
            .advance(BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("probe while unreadable");
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(rig.newest(&session).await, head);
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        assert_eq!(
            rig.waiting(&session)
                .await
                .first()
                .expect("waiting")
                .hold_reason,
            None
        );
    }
    super::super::alter_log(
        &rig,
        "ALTER TABLE session_body_blobs RENAME COLUMN hidden_size TO full_bytes",
    )
    .await;
    const MAX_RECOVERY_PROBES: usize = 200;
    for _ in 0..MAX_RECOVERY_PROBES {
        if rig.agent.running().is_some() {
            break;
        }
        rig.clock
            .advance(BUSY_RECOVERY_PROBE_INTERVAL)
            .expect("advance");
        // Give the SQLite worker a round trip between recovery probes.
        let _progress = rig.newest(&session).await;
    }
    assert!(
        rig.agent.running().is_some(),
        "agent did not start after {MAX_RECOVERY_PROBES} recovery probes with the body readable"
    );
    assert_eq!(rig.agent.prompt_for(&id).expect("delivered").text, body);
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    watches.close().await;
}
