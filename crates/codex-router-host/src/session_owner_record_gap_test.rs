//! Waiting for the session history is recoverable. A duplicate terminal is a real refusal.
use super::*;
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

#[path = "session_owner_full_probe_test.rs"]
pub(super) mod full_probe;
#[path = "session_owner_recording_wait_test.rs"]
mod recording_wait;

#[tokio::test(flavor = "current_thread")]
async fn history_held_past_ten_seconds_keeps_the_batch_and_the_owner() {
    within_steps(2_000_000, "waiting for history", observe_gap(true)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_turn_end_saved_after_ten_seconds_is_retained_and_recovery_is_logged_once() {
    within_steps(2_000_000, "ten-second late save", late_save_recovery()).await;
}

async fn late_save_recovery() {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let held = gate.hold();
    setup
        .script
        .finish_prompt(incarnation)
        .expect("prompt reply");
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());

    wait_for_writer_backlog(&log).await;
    setup.fixture.clock.advance(Duration::from_secs(9)).unwrap();
    assert_eq!(owner.save_status_for_test().oldest_unsaved_ms, 9000);
    assert!(lines.try_recv().is_err());
    setup.fixture.clock.advance(Duration::from_secs(1)).unwrap();
    let (level, warning) = within_steps(250_000, "late save warning", lines.recv())
        .await
        .unwrap();
    assert_eq!(level, tracing::Level::WARN);
    assert!(
        warning.contains("session record fell behind")
            && warning.contains(SCRIPTED_SESSION)
            && warning.contains("oldest_unsaved_ms=10000 ")
            && warning.contains("waiting_publications=1 "),
        "{warning}"
    );
    assert_eq!(
        log.head(&key).await.unwrap().unwrap().newest_event_number,
        1
    );

    drop(held);
    within_steps(
        250_000,
        "waiting for TurnEnded on original live attachment after release",
        async {
            loop {
                match live.next_event().await {
                    SessionEvent::TurnEnded { .. } => break,
                    SessionEvent::ResyncRequired { .. } => {
                        panic!("attachment reset before TurnEnded")
                    }
                    _ => {}
                }
            }
        },
    )
    .await;
    wait_for_settled_publications(&owner).await;
    assert_eq!(owner.save_status_for_test().unsaved, 0);
    assert_eq!(owner.save_status_for_test().lost, 0);
    let (level, recovery) = within_steps(250_000, "late save recovery", lines.recv())
        .await
        .unwrap();
    assert_eq!(level, tracing::Level::INFO);
    assert!(
        recovery.contains("session record caught up") && recovery.contains(SCRIPTED_SESSION),
        "{recovery}"
    );
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    let turn = input.turn.0.to_string();
    let [start, end] = cut.events.as_slice() else {
        panic!("one turn saved exactly once")
    };
    assert!(
        matches!(&start.record.payload, SessionLogEventPayload::TurnStarted { turn_id } if turn_id.as_str() == turn)
    );
    assert!(
        matches!(&end.record.payload, SessionLogEventPayload::TurnEnded {
        turn_id, outcome: switchboard_session_log::TurnEndOutcome::Ended
    } if turn_id.as_str() == turn)
    );
    setup.door.shutdown().await;
    gate.finish().await;
    assert!(lines.try_recv().is_err());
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
    setup.script.finish_prompt(incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    if hold_history {
        setup
            .fixture
            .clock
            .advance(Duration::from_secs(11))
            .unwrap();
        let (level, warning) = lines.recv().await.unwrap();
        assert_eq!(level, tracing::Level::WARN);
        assert!(
            warning.contains("session record fell behind")
                && warning.contains(SCRIPTED_SESSION)
                && warning.contains("waiting_publications=1 "),
            "{warning}"
        );
        let status = owner.save_status_for_test();
        assert_eq!(
            (status.unsaved, status.lost, status.oldest_unsaved_ms),
            (1, 0, 11_000)
        );
        assert_eq!(
            log.head(&key).await.unwrap().unwrap().newest_event_number,
            1
        );
    }
    drop(held);
    wait_for_settled_publications(&owner).await;
    mailbox_barrier(&owner, &input).await;
    let status = owner.save_status_for_test();
    assert_eq!(
        (status.unsaved, status.lost),
        (0, usize::from(!hold_history))
    );
    if !hold_history {
        let (level, refused) = lines.try_recv().expect("refused batch before loss summary");
        assert_eq!(level, tracing::Level::WARN);
        assert!(
            refused.contains("session record batch refused")
                && refused.contains(&format!("session_id={SCRIPTED_SESSION:?} "))
                && refused.contains("reason=\"turnNotOpen\" "),
            "{refused}"
        );
    }
    let (level, fields) = lines.recv().await.unwrap();
    if hold_history {
        assert_eq!(level, tracing::Level::INFO);
        assert!(fields.contains("session record caught up"), "{fields}");
    } else {
        assert_eq!(level, tracing::Level::WARN);
        assert!(
            fields.contains("session record is incomplete") && fields.contains("lost_batches=1 "),
            "{fields}"
        );
    }
    assert!(fields.contains(SCRIPTED_SESSION), "{fields}");
    assert!(lines.try_recv().is_err(), "only one outcome for the gap");
    assert_eq!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_turn(&cut, &input, 0);
    if hold_history {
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
    let remaining = std::iter::from_fn(|| lines.try_recv().ok()).collect::<Vec<_>>();
    if hold_history {
        assert!(remaining.is_empty(), "{remaining:?}");
    } else {
        assert!(
            remaining
                .iter()
                .all(|(_, line)| line.contains("session stopped with unsaved records")),
            "{remaining:?}"
        );
    }
}
