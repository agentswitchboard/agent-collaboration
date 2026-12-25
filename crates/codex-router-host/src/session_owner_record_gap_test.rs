//! A history-lock refusal and a log refusal have different first causes.
use super::*;
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

#[tokio::test(flavor = "current_thread")]
async fn history_held_past_staging_deadline_loses_the_batch_but_not_the_owner() {
    within_steps(2_000_000, "history staging timeout", observe_gap(true)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn duplicate_turn_end_is_refused_by_the_real_writer_and_logged_once() {
    within_steps(2_000_000, "duplicate terminal refusal", observe_gap(false)).await;
}

async fn observe_gap(hold_history: bool) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, _) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let mut snapshots = owner.snapshots();
    let incarnation = snapshots.borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    assert_eq!(
        log.head(&key).await.unwrap().unwrap().newest_event_number,
        1
    );

    let held = if hold_history {
        Some(held_by_test(
            setup.hub.hold_history_for_test(board.clone()).await,
        ))
    } else {
        log.commit_events(
            key.clone(),
            None,
            vec![log.new_event(SessionLogEventPayload::TurnEnded {
                turn_id: input.turn.0.to_string().parse().unwrap(),
                outcome: switchboard_session_log::TurnEndOutcome::Ended,
            })],
        )
        .await
        .unwrap();
        None
    };
    let checkpoint = setup.fixture.clock.wait_checkpoint();
    setup.script.finish_prompt(incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    if hold_history {
        // Wait for both the owner deadline and the staging lock timeout to be armed.
        let due = router_clock::ClockInstant::ZERO.after(Duration::from_secs(10));
        within_steps(250_000, "owner and staging deadlines armed", async {
            while setup
                .fixture
                .clock
                .active_waits()
                .iter()
                .filter(|wait| {
                    wait.id >= checkpoint && wait.deadline == due && wait.first_polled_at.is_some()
                })
                .count()
                < 2
            {
                tokio::task::yield_now().await;
            }
        })
        .await;
        setup
            .fixture
            .clock
            .advance(Duration::from_secs(11))
            .unwrap();
    }
    snapshots
        .wait_for(|s| matches!(s.publication, PublicationStatus::Degraded { .. }))
        .await
        .unwrap();
    wait_for_settled_publications(&owner).await;
    mailbox_barrier(&owner, &input).await;
    let (level, fields) = lines.try_recv().unwrap();
    assert_eq!(level, tracing::Level::WARN);
    let expected = if hold_history {
        "saveTimedOut"
    } else {
        "saveRefused"
    };
    assert!(
        fields.contains("session record fell behind")
            && fields.contains(SCRIPTED_SESSION)
            && fields.contains(expected),
        "{fields}"
    );
    assert!(lines.try_recv().is_err(), "only one warning for the gap");
    drop(held);
    assert_eq!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_eq!(cut.events.len(), if hold_history { 1 } else { 2 });
    assert!(matches!(
        cut.events.first().unwrap().record.payload,
        SessionLogEventPayload::TurnStarted { .. }
    ));
    assert_eq!(
        cut.events
            .iter()
            .filter(|event| matches!(
                event.record.payload,
                SessionLogEventPayload::TurnEnded { .. }
            ))
            .count(),
        usize::from(!hold_history)
    );
    if hold_history {
        // The missing stamp requires the owner's scheduled rebase. The old
        // attachment cannot be used after a rebase, so observe a fresh one.
        setup
            .fixture
            .clock
            .advance(Duration::from_secs(10))
            .unwrap();
        within_steps(
            250_000,
            "owner confirms its scheduled rebase",
            snapshots.wait_for(|s| s.publication == PublicationStatus::Current),
        )
        .await
        .unwrap();
        let (level, recovery) = lines.try_recv().unwrap();
        assert_eq!(level, tracing::Level::INFO);
        assert!(recovery.contains("session record caught up"), "{recovery}");
        let mut live = setup.hub.attach_loaded_live(&board).await.unwrap();
        let (next, caller) = setup.start_watcher_turn(&owner).await;
        assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
        setup
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            next.input
        );
        script::assert_prompt_end(&next, caller.terminal.await.unwrap());
        within_steps(
            250_000,
            "live reader missed the later turn end after history recovery",
            async {
                loop {
                    if let SessionEvent::TurnEnded { turn_id, outcome } =
                        live.receiver.recv().await.unwrap().event
                        && turn_id == next.turn.0.to_string()
                    {
                        assert!(matches!(
                            outcome,
                            TurnOutcome::Ended {
                                stop_reason: StopReason::EndTurn,
                                ..
                            }
                        ));
                        break;
                    }
                }
            },
        )
        .await;
        assert_eq!(
            setup.owner().snapshots().borrow().owner.incarnation,
            incarnation
        );
        let events = setup.script.run_events(incarnation).unwrap();
        events
            .send(SessionLifecycleFact::RunObservationFailed {
                run: next.generation,
            })
            .await
            .unwrap();
        snapshots
            .wait_for(|s| matches!(s.lifecycle, SessionLifecycle::NotLoaded { .. }))
            .await
            .unwrap();
        setup.restore(&owner).await;
        setup
            .observe(|event| matches!(event, ScriptObservation::LiveReported))
            .await;
        assert!(
            matches!(snapshots.borrow().lifecycle, SessionLifecycle::Live {generation} if generation != next.generation)
        );
        assert_eq!(snapshots.borrow().owner.incarnation, incarnation);
    }
    setup.door.shutdown().await;
    assert!(
        lines.try_recv().is_err(),
        "unexpected extra session warning"
    );
}
