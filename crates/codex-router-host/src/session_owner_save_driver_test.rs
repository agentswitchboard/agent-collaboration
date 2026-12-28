//! Lose the staging driver before or after it hands the batch to the writer.
use super::*;

#[tokio::test(flavor = "current_thread")]
async fn review_674_driver_panic_ends_the_coalesced_batches_and_the_next_save_runs() {
    within_steps(2_000_000, "save driver crash", crash_after_planning()).await;
}

async fn crash_after_planning() {
    use switchboard_session_events::{
        DurablePublicationOutcome, DurablePublisher,
        owner_inbox::{
            HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact,
            HubPublicationStamp, InboxAppliedState,
        },
    };

    let (setup, log, gate) = load_with_writer_gate(shared_controls()).await;
    let _reader = attach_after_load(&setup).await;
    let owner = setup.owner();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let (inbox, worker) = setup.hub.owner_inbox(board.clone(), NonZeroUsize::MIN);
    assert!(worker.is_none());
    let incarnation = owner.snapshots().borrow().owner.incarnation.0;
    let InboxAppliedState::Live {
        last_applied_stamp: Some(last),
        ..
    } = inbox.applied_state(incarnation)
    else {
        panic!("loaded owner")
    };
    let publisher = DurablePublisher::for_hub_session(&setup.hub, &board, inbox);
    let stamp = |offset: u64| HubPublicationStamp {
        incarnation,
        sequence: last + offset,
    };
    let start = |id: &str| {
        HubPublicationFact::Event(SessionEvent::TurnStarted {
            turn_id: id.to_owned(),
            input_id: InputId::generate(),
        })
    };
    let end = |id: &str| {
        HubPublicationFact::Event(SessionEvent::TurnEnded {
            turn_id: id.to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        })
    };
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let crashed = Arc::new(AtomicBool::new(false));
    let entered = crashed.clone();
    publisher.after_plan_for_test(move || {
        entered.store(true, Ordering::Release);
        panic!("stop this save driver after planning");
    });
    // No yield before the rebase boundary. Both first batches leave the queue together.
    let first = publisher.publish_commit(stamp(1), vec![start("first")], 0);
    let second = publisher.publish_commit(stamp(2), vec![end("first")], 0);
    let rebase = publisher.publish_rebase(
        stamp(3),
        HubPublicationBaseline {
            state: SessionState::Idle,
            turn_running: false,
            active_turn_id: None,
            capabilities: None,
            settings: None,
            skills: SkillView::Unknown,
            history: HubHistoryAvailability::Available,
        },
    );
    let next = publisher.publish_commit(stamp(4), vec![start("next"), end("next")], 0);
    assert_eq!(first.await, DurablePublicationOutcome::NotShown);
    assert_eq!(second.await, DurablePublicationOutcome::NotShown);
    assert!(crashed.load(Ordering::Acquire));
    assert_eq!(rebase.await, DurablePublicationOutcome::Shown);
    assert_eq!(next.await, DurablePublicationOutcome::Shown);
    let cut = log
        .durable_cut(publisher.session_key(), 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cut.events.len(), 2);
    assert!(
        matches!(&cut.events[0].record.payload, SessionLogEventPayload::TurnStarted { turn_id } if turn_id.as_str() == "next")
    );
    assert!(
        matches!(&cut.events[1].record.payload, SessionLogEventPayload::TurnEnded { turn_id, .. } if turn_id.as_str() == "next")
    );
    let status = owner.save_status_for_test();
    assert_eq!(
        (status.unsaved, status.lost),
        (0, 2),
        "driver left its batches waiting"
    );
    for _ in 0..2 {
        assert_driver_warning(&mut lines, "saveDriverCrashed");
    }
    let (_, summary) = lines.try_recv().unwrap();
    assert!(
        summary.contains("session record is incomplete") && summary.contains("lost_batches=2 "),
        "{summary}"
    );
    setup.door.shutdown().await;
    gate.finish().await;
    let reports = stop_lines(&mut lines);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(
        reports[0].1.contains(LOST) && reports[0].1.contains("reason=\"alreadyLost\" "),
        "{reports:?}"
    );
}

fn assert_driver_warning(lines: &mut StopLines, reason: &str) {
    let (level, fields) = lines.try_recv().expect("driver loss warning");
    assert_eq!(level, tracing::Level::WARN);
    assert!(
        fields.contains("session record batch given up")
            && fields.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
            && fields.contains(&format!("reason={reason:?} ")),
        "{fields}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn review_674_driver_panic_after_submission_recovers_the_saved_text_once_by_rebase() {
    use switchboard_session_events::DurablePublisher;
    within_steps(2_000_000, "lost driver receipt", async {
        let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let fixture = StoreFixture::new(clock.clone()).await;
        let (log, gate) = writer_gate::open_gated_writer(&fixture).await;
        let (turn, terminal) = RecordedTurn::start(fixture, &log, 1).await;
        let owner = turn.session.owner();
        let board = ProviderIdentity::session_to_board(&turn.session.target).unwrap();
        let (inbox, worker) = turn
            .session
            .hub
            .owner_inbox(board.clone(), NonZeroUsize::MIN);
        assert!(worker.is_none());
        let publisher = DurablePublisher::for_hub_session(&turn.session.hub, &board, inbox);
        let (sender, mut lines) = mpsc::unbounded_channel();
        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(RecordEvents(sender)),
        );
        let held = gate.hold();
        let (submitted, reached) = oneshot::channel();
        publisher.after_submit_for_test(move || {
            submitted.send(()).unwrap();
            panic!("lose the receipt after the writer took the batch");
        });
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        turn.session
            .script
            .run_events(incarnation)
            .unwrap()
            .send(answer_item(&turn.input, 0))
            .await
            .unwrap();
        reached.await.unwrap();
        assert_eq!(log.queued_requests_for_test(), 1);
        let status = owner.save_status_for_test();
        assert_eq!(
            (status.unsaved, status.lost),
            (0, 1),
            "the in-flight outcome is unknown"
        );
        assert_driver_warning(&mut lines, "saveDriverCrashedOutcomeUnknown");
        wait_for_settled_publications(&owner).await;
        owner.drain_events_for_test().await;
        drop(held);
        while !log.is_idle() {
            tokio::task::yield_now().await;
        }
        let cut = log
            .durable_cut(publisher.session_key(), 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cut.events.len(), 2);
        assert_saved_items(&cut, &turn.input, 1);
        assert_eq!(turn.session.hub.durable_events(&board).await.len(), 1);
        clock.advance(Duration::from_secs(10)).unwrap();
        within_steps(250_000, "owner rebase includes the missing answer", async {
            while turn.session.hub.durable_events(&board).await.len() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(turn.session.hub.durable_events(&board).await, cut.events);
        turn.session.script.finish_prompt(incarnation).unwrap();
        script::assert_prompt_end(&turn.input, terminal.await.unwrap());
        wait_for_settled_publications(&owner).await;
        let complete = log
            .durable_cut(publisher.session_key(), 0)
            .await
            .unwrap()
            .unwrap();
        assert_saved_turn(&complete, &turn.input, 1);
        assert_eq!(
            turn.session.hub.durable_events(&board).await,
            complete.events
        );
        turn.session.door.shutdown().await;
        gate.finish().await;
        assert_eq!(owner.save_status_for_test().lost, 1);
        assert!(
            std::iter::from_fn(|| lines.try_recv().ok())
                .all(|(_, fields)| !fields.contains(BATCH_LOSS))
        );
    })
    .await;
}

#[path = "session_owner_rollback_stop_test.rs"]
mod rollback_stop;
