//! Exercise the save handoff shared by both managed pool retirement callbacks.
use super::*;
use crate::external_provider_supervisor::ManagedDoorSaves;
use std::sync::atomic::{AtomicBool, Ordering};
use switchboard_harness_controller::external_provider_supervisor::account_doors::Door;

fn register_workers(fixture: &StopFixture, saves: &ManagedDoorSaves) -> [Door; 2] {
    fixture.turns.each_ref().map(|turn| {
        let door = fixture
            .supervisor
            .test_state()
            .for_session(&turn.session.target)
            .unwrap();
        saves.register(&door);
        door
    })
}

#[tokio::test(flavor = "current_thread")]
async fn managed_stop_takes_over_waiting_retirements_without_restarting_their_warnings() {
    within_steps(
        2_000_000,
        "retirement already waiting for the writer",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let fixture = two_endpoints().await;
            let saves = ManagedDoorSaves::default();
            let workers = register_workers(&fixture, &saves);
            let failed = AtomicBool::new(false);
            fixture.turns[0].release_connection.cancel();
            let mut retiring = futures_util::future::join_all(
                workers.map(|door| saves.retire(door, &failed, || {})),
            );
            while !fixture
                .turns
                .iter()
                .all(|turn| turn.connection_stopped.is_cancelled())
            {
                assert!(futures_util::poll!(&mut retiring).is_pending());
                tokio::task::yield_now().await;
            }
            fixture.clock.advance(Duration::from_secs(10)).unwrap();
            assert!(futures_util::poll!(&mut retiring).is_pending());
            assert_backlogs(&mut lines, WAITING, &fixture.turns, 10_000);
            saves.begin_endpoint_stop();
            retiring.await;
            assert!(!failed.load(Ordering::Acquire));

            let stop_now = CancellationToken::new();
            let mut drain = Box::pin(saves.finish_saves(&stop_now));
            assert!(futures_util::poll!(&mut drain).is_pending());
            drop(fixture.held);
            drain.await;
            fixture.gate.finish().await;
            for turn in &fixture.turns {
                turn.assert_saved(&fixture.log).await;
            }
            let saved = stop_lines(&mut lines);
            assert_eq!(saved.len(), 2, "{saved:?}");
            assert!(
                saved
                    .iter()
                    .all(|(level, line)| *level == tracing::Level::INFO && line.contains(SAVED))
            );
        },
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn managed_stop_keeps_a_timed_out_worker_in_the_second_request_report() {
    within_steps(
        2_000_000,
        "managed worker outlives its program deadline",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let fixture = two_endpoints().await;
            let saves = ManagedDoorSaves::default();
            let workers = register_workers(&fixture, &saves);
            let failed = AtomicBool::new(false);
            saves.begin_endpoint_stop();
            let mut retiring = futures_util::future::join_all(
                workers.map(|door| saves.retire(door, &failed, || {})),
            );
            // The pools track retirements in their own tasks. Only the supervisor's
            // wait for those tasks expires. The first connection is still blocked.
            let mut deadline = Box::pin(router_clock::timeout(
                fixture.clock.as_ref(),
                Duration::from_secs(15),
                &mut retiring,
            ));
            while !fixture
                .turns
                .iter()
                .all(|turn| turn.connection_stopping.is_cancelled())
            {
                assert!(futures_util::poll!(&mut deadline).is_pending());
                tokio::task::yield_now().await;
            }
            fixture.clock.advance(Duration::from_secs(15)).unwrap();
            assert!(deadline.await.is_err());
            assert!(!fixture.turns[0].connection_stopped.is_cancelled());
            let stop_now = CancellationToken::new();
            let mut drain = Box::pin(saves.finish_saves(&stop_now));
            assert!(futures_util::poll!(&mut drain).is_pending());
            fixture.clock.advance(Duration::from_secs(10)).unwrap();
            assert!(futures_util::poll!(&mut drain).is_pending());
            assert_backlogs(&mut lines, WAITING, &fixture.turns, 25_000);
            fixture.turns[0].release_connection.cancel();
            retiring.await;
            assert!(!failed.load(Ordering::Acquire));
            stop_now.cancel();
            assert!(futures_util::poll!(&mut drain).is_pending());
            assert_backlogs(&mut lines, LOST, &fixture.turns, 25_000);
            drop(fixture.held);
            drain.await;
            fixture.gate.finish().await;
            assert!(stop_lines(&mut lines).is_empty());
        },
    )
    .await;
}

const NEIGHBOUR: &str = "scripted-neighbour";

fn shared_controls() -> ScriptControls {
    ScriptControls {
        additional_session: Some(NEIGHBOUR),
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    }
}

fn replacement_door(setup: &ScriptedSession) -> RecordingDoor {
    recording_door_on_hub(
        &setup.fixture.store,
        &setup.fixture.clock,
        setup.hub.clone(),
        shared_controls(),
    )
}

fn switch_program(setup: &mut ScriptedSession, replacement: RecordingDoor) {
    setup.door = replacement.door;
    setup.script = replacement.script;
    setup.observations = replacement.observations;
    setup.preparation = replacement.preparation;
}

async fn load_on_current_door(setup: &mut ScriptedSession) -> Arc<SessionOwnerAddress> {
    let owner = setup
        .door
        .open(setup.target.clone(), Default::default())
        .expect("session must be available on the new program");
    setup.restore(&owner).await;
    setup
        .observe(|event| matches!(event, ScriptObservation::LiveReported))
        .await;
    owner
}

async fn finished_prompt(setup: &mut ScriptedSession, items: usize) -> OwnerInput {
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    let taken = setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    assert!(matches!(taken, ScriptObservation::PromptTaken(auth)
        if auth.incarnation == incarnation && auth.input_id == input.input));
    let events = setup.script.run_events(incarnation).unwrap();
    for index in 0..items {
        events.send(answer_item(&input, index)).await.unwrap();
    }
    mailbox_barrier(&owner, &input).await;
    setup.script.finish_prompt(incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    owner.drain_events_for_test().await;
    input
}

#[tokio::test(flavor = "current_thread")]
async fn review_674_program_exit_releases_both_sessions_while_the_first_history_is_held() {
    within_steps(2_000_000, "managed program replacement", async {
        let (mut setup, log, gate) = load_with_writer_gate(shared_controls()).await;
        let first = setup.target.clone();
        let old_first = setup.owner();
        let _reader = attach_after_load(&setup).await;
        let board = ProviderIdentity::session_to_board(&first).unwrap();
        let key = switchboard_session_events::session_log_key(&board);
        let second = setup.fixture.record_session(NEIGHBOUR).await;
        setup.target = second.clone();
        let old_second = load_on_current_door(&mut setup).await;
        let _reader = attach_after_load(&setup).await;
        setup.target = first.clone();

        let history = held_by_test(setup.hub.hold_history_for_test(board).await);
        let original = finished_prompt(&mut setup, 1).await;
        assert_eq!(old_first.save_status_for_test().unsaved, 3);
        assert_eq!(old_second.save_status_for_test(), Default::default());

        let stopped = CancellationToken::new();
        let release = CancellationToken::new();
        release.cancel();
        let binding = ExternalProviderBinding::for_fixture_door(
            &setup.fixture,
            Arc::new(std::sync::OnceLock::from(setup.door.clone())),
            CancellationToken::new(),
            release,
            stopped.clone(),
        );
        let supervisor = ExternalProviderSupervisor::new(
            vec![binding],
            setup.fixture.store.clone(),
            setup.fixture.clock.clone(),
        )
        .unwrap();
        let worker = supervisor.test_state().for_session(&first).unwrap();
        let saves = ManagedDoorSaves::default();
        saves.register(&worker);
        let failed = AtomicBool::new(false);
        let mut retiring = Box::pin(saves.retire(worker, &failed, || {}));
        while !stopped.is_cancelled() {
            assert!(futures_util::poll!(&mut retiring).is_pending());
            tokio::task::yield_now().await;
        }
        assert!(old_first.snapshots().has_changed().is_err());
        assert!(old_second.snapshots().has_changed().is_err());
        let next = replacement_door(&setup);
        switch_program(&mut setup, next);
        setup.target = second;
        let new_second = load_on_current_door(&mut setup).await;
        let other = finished_prompt(&mut setup, 1).await;
        wait_for_settled_publications(&new_second).await;
        let other_board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let other_key = switchboard_session_events::session_log_key(&other_board);
        assert_saved_turn(
            &log.durable_cut(&other_key, 0).await.unwrap().unwrap(),
            &other,
            1,
        );
        assert_eq!(old_first.save_status_for_test().unsaved, 3);
        assert!(futures_util::poll!(&mut retiring).is_pending());

        setup.target = first;
        let new_first = load_on_current_door(&mut setup).await;
        assert_eq!(new_first.save_status_for_test().unsaved, 4);
        let following = finished_prompt(&mut setup, 0).await;
        assert_eq!(new_first.save_status_for_test().unsaved, 6);
        drop(history);
        retiring.await;
        assert!(!failed.load(Ordering::Acquire));
        wait_for_settled_publications(&new_first).await;
        setup.door.shutdown().await;
        gate.finish().await;
        let mut cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
        assert_eq!(cut.events.len(), 5);
        let later = cut.events.split_off(3);
        assert_saved_turn(&cut, &original, 1);
        cut.events = later;
        assert_saved_turn(&cut, &following, 0);
        for owner in [old_first, old_second, new_first, new_second] {
            assert_eq!(owner.save_status_for_test(), Default::default());
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn review_674_refused_open_can_retry_on_the_same_door_after_the_owner_ends() {
    within_steps(2_000_000, "retry a refused open", async {
        let (mut setup, _log, gate) = load_with_writer_gate(shared_controls()).await;
        let _reader = attach_after_load(&setup).await;
        let next = replacement_door(&setup);
        assert!(matches!(
            next.door.open(setup.target.clone(), Default::default()),
            Err(OwnerDoorError::Unavailable)
        ));
        assert!(next.door.existing(&setup.target).is_none());
        setup.door.shutdown().await;
        switch_program(&mut setup, next);
        let owner = load_on_current_door(&mut setup).await;
        assert!(matches!(
            owner.snapshots().borrow().lifecycle,
            SessionLifecycle::Live { .. }
        ));
        setup.door.shutdown().await;
        gate.finish().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn review_674_stop_does_not_wait_for_a_reader_only_offer_behind_history() {
    within_steps(2_000_000, "stop with a reader-only offer", async {
        let (setup, log, gate) = load_with_writer_gate(shared_controls()).await;
        let _reader = attach_after_load(&setup).await;
        let owner = setup.owner();
        let snapshot = owner.snapshots().borrow().clone();
        let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
            panic!("session not live")
        };
        let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let held = held_by_test(setup.hub.hold_history_for_test(board).await);
        setup
            .script
            .run_events(snapshot.owner.incarnation)
            .unwrap()
            .send(SessionLifecycleFact::SkillView {
                run: generation,
                view: SkillView::Unknown.into(),
            })
            .await
            .unwrap();
        owner.drain_events_for_test().await;
        assert!(!owner.publications_settled_for_test());
        assert_eq!(owner.save_status_for_test(), Default::default());
        assert!(log.is_idle());
        within_steps(250_000, "only the reader is waiting", setup.door.shutdown()).await;
        assert!(owner.publications_settled_for_test());
        assert_eq!(owner.save_status_for_test(), Default::default());
        drop(held);
        gate.finish().await;
    })
    .await;
}

#[path = "session_owner_save_driver_test.rs"]
mod save_driver;

#[tokio::test(flavor = "current_thread")]
async fn review_674_stop_releases_a_rebase_already_waiting_for_history() {
    use provider_session_machines::session_owner::{BatchId, OwnerEvent, PublicationResult};
    use switchboard_session_events::owner_inbox::InboxAppliedState;

    within_steps(2_000_000, "stop with only a rebase", async {
        let (setup, log, gate) = load_with_writer_gate(shared_controls()).await;
        let _reader = attach_after_load(&setup).await;
        let owner = setup.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let (inbox, _) = setup.hub.owner_inbox(board.clone(), NonZeroUsize::MIN);
        let InboxAppliedState::Live {
            last_applied_stamp: Some(sequence),
            ..
        } = inbox.applied_state(incarnation.0)
        else {
            panic!("expected an applied owner publication");
        };
        let held = held_by_test(setup.hub.hold_history_for_test(board).await);
        owner
            .report_event(OwnerEvent::Publication(PublicationResult::Refused(
                BatchId {
                    incarnation,
                    sequence,
                },
            )))
            .unwrap();
        owner.drain_events_for_test().await;
        setup
            .fixture
            .clock
            .advance(Duration::from_secs(10))
            .unwrap();
        within_steps(250_000, "owner issued its rebase", async {
            while owner.publications_settled_for_test() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        owner.drain_events_for_test().await;
        assert_eq!(owner.save_status_for_test(), Default::default());
        assert!(log.is_idle());
        within_steps(
            250_000,
            "rebase releases on inbox closure",
            setup.door.shutdown(),
        )
        .await;
        assert!(owner.publications_settled_for_test());
        assert_eq!(
            inbox.applied_state(incarnation.0),
            InboxAppliedState::Closed
        );
        drop(held);
        gate.finish().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn review_674_old_door_finishes_while_successor_saves_are_still_waiting() {
    within_steps(2_000_000, "only wait for the retiring program", async {
        let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let fixture = StoreFixture::new(clock.clone()).await;
        let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
        let (turn, terminal) = RecordedTurn::start(fixture, &log, 0).await;
        let held_writer = gate.hold();
        turn.queue_answer(terminal).await;
        while log.queued_requests_for_test() != 1 {
            tokio::task::yield_now().await;
        }
        let mut setup = turn.session;
        let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let key = switchboard_session_events::session_log_key(&board);
        let old = setup.door.clone();
        old.finish_agent_work().await;
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        // The first save is past staging. Only the successor needs history now.
        let held_history = held_by_test(setup.hub.hold_history_for_test(board).await);
        let next = replacement_door(&setup);
        switch_program(&mut setup, next);
        let owner = load_on_current_door(&mut setup).await;
        let later = finished_prompt(&mut setup, 0).await;
        assert_eq!(owner.save_status_for_test().unsaved, 4);

        let stop_now = CancellationToken::new();
        let mut retiring = Box::pin(old.finish_saves(&stop_now));
        assert!(futures_util::poll!(&mut retiring).is_pending());
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(futures_util::poll!(&mut retiring).is_pending());
        let waiting = stop_lines(&mut lines);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert!(
            waiting[0].1.contains(WAITING)
                && waiting[0].1.contains("waiting_publications=1 ")
                && waiting[0].1.contains("oldest_unsaved_ms=10000 ")
                && waiting[0].1.contains("reason=\"notSavedYet\" "),
            "{waiting:?}"
        );
        drop(held_writer);
        within_steps(250_000, "old save finished with newer save held", retiring).await;
        assert_eq!(owner.save_status_for_test().unsaved, 3);
        let reports = stop_lines(&mut lines);
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(reports[0].1.contains(SAVED));
        let prefix = log.durable_cut(&key, 0).await.unwrap().unwrap();
        assert_saved_turn(&prefix, &turn.input, 0);
        drop(held_history);
        wait_for_settled_publications(&owner).await;
        assert_eq!(owner.save_status_for_test(), Default::default());
        setup.door.shutdown().await;
        gate.finish().await;
        let suffix = log.durable_cut(&key, 2).await.unwrap().unwrap();
        assert_saved_turn(&suffix, &later, 0);
    })
    .await;
}
