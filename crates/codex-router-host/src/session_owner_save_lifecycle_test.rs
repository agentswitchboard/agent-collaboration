//! Scripted truth is the complete ordered turn, including a task's last accepted events.
use super::*;
use std::time::Duration;
use switchboard_session_events::SessionLiveChange;
use switchboard_session_log::StoredSessionLogEvent;
use tracing_subscriber::layer::SubscriberExt;

struct ReceiptsAtRecovery {
    changes: std::sync::Mutex<tokio::sync::broadcast::Receiver<SessionLiveChange>>,
    observed: mpsc::UnboundedSender<Vec<StoredSessionLogEvent>>,
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ReceiptsAtRecovery {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != "session_access" {
            return;
        }
        let mut caught_up = false;
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                if field.name() == "message"
                    && format!("{value:?}").contains("session record caught up")
                {
                    caught_up = true;
                }
            },
        );
        if caught_up {
            // Freeze the writer's forced-commit receipts synchronously at the log line.
            // A later save cannot repair a premature announcement in this observation.
            let mut changes = self.changes.lock().unwrap();
            let mut saved = Vec::new();
            loop {
                match changes.try_recv() {
                    Ok(SessionLiveChange::Saved(event)) => saved.push(*event),
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                    Err(error) => panic!("lost writer receipts: {error}"),
                }
            }
            self.observed.send(saved).unwrap();
        }
    }
}

const ITEMS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    History,
    FirstWrite,
    Replacement,
}

#[tokio::test(flavor = "current_thread")]
async fn save_lifecycle_history_blocked_for_five_minutes_keeps_every_item_and_turn_end() {
    within_steps(2_000_000, "blocked history", exercise(Fault::History)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn save_lifecycle_first_prompt_with_writer_paused_for_88_seconds_is_saved_once() {
    within_steps(2_000_000, "first prompt", exercise(Fault::FirstWrite)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn save_lifecycle_replacing_a_task_preserves_its_waiting_items_and_turn_end() {
    within_steps(2_000_000, "task replacement", exercise(Fault::Replacement)).await;
}

async fn exercise(fault: Fault) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let writer = (fault == Fault::FirstWrite).then(|| gate.hold());
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    let history = if writer.is_none() {
        while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
        wait_for_settled_publications(&owner).await;
        Some(held_by_test(setup.hub.hold_history_for_test(board).await))
    } else {
        None
    };
    let (observed, mut recoveries) = mpsc::unbounded_channel();
    let receipts = if history.is_some() {
        let cut = log.capture_head_and_subscribe(&key).await.unwrap().unwrap();
        assert_eq!(cut.durable_head, 1);
        Some(ReceiptsAtRecovery {
            changes: std::sync::Mutex::new(cut.changes),
            observed,
        })
    } else {
        None
    };
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(RecordEvents(sender))
            .with(receipts),
    );
    for index in 0..ITEMS {
        events.send(answer_item(&input, index)).await.unwrap();
    }
    mailbox_barrier(&owner, &input).await;
    setup.script.finish_prompt(incarnation).unwrap();
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    wait_for_writer_backlog(&log).await;
    let clock = &setup.fixture.clock;
    if fault == Fault::Replacement {
        owner.abort_registered_task_for_test();
        within_steps(250_000, "replacement installed", async {
            while setup.owner().snapshots().borrow().owner.incarnation == incarnation {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }
    let mut caught_up = 0;
    let mut behind = 0;
    let unsaved = ITEMS + 1 + usize::from(history.is_none());
    let steps = if fault == Fault::FirstWrite { 8 } else { 30 };
    for step in 1..=steps {
        clock.advance(Duration::from_secs(10)).unwrap();
        tokio::task::yield_now().await;
        let status = setup.owner().save_status_for_test();
        assert_eq!(
            (status.unsaved, status.lost, status.oldest_unsaved_ms),
            (unsaved, 0, step * 10_000)
        );
        let cut = log.durable_cut(&key, 0).await.unwrap();
        assert_eq!(
            cut.as_ref().map_or(0, |cut| cut.events.len()),
            usize::from(history.is_some())
        );
        while let Some((level, line)) = if step == 1 && behind == 0 {
            lines.recv().await
        } else {
            lines.try_recv().ok()
        } {
            if line.contains("session record fell behind") {
                assert_eq!(level, tracing::Level::WARN);
                assert!(
                    line.contains(&format!("waiting_publications={unsaved} ")),
                    "{line}"
                );
                assert!(line.contains("oldest_unsaved_ms=10000 "), "{line}");
                behind += 1;
            }
            assert!(!line.contains("session record is incomplete"), "{line}");
            if line.contains("session record caught up") {
                assert_saved_turn(&cut.expect("caught up without a history"), &input, ITEMS);
                panic!("reported caught up while {fault:?} was still blocking the log");
            }
        }
    }
    if fault == Fault::FirstWrite {
        clock.advance(Duration::from_secs(8)).unwrap();
        assert_eq!(owner.save_status_for_test().oldest_unsaved_ms, 88_000);
    }
    assert_eq!(behind, 1);
    let held_history = history.is_some();
    drop(history);
    drop(writer);
    wait_for_settled_publications(&owner).await;
    wait_for_settled_publications(&setup.owner()).await;
    setup.door.shutdown().await;
    gate.finish().await;
    let cut = log
        .durable_cut(&key, 0)
        .await
        .unwrap()
        .expect("missing turn");
    let status = setup.owner().save_status_for_test();
    assert_eq!(
        (status.unsaved, status.lost, status.oldest_unsaved_ms),
        (0, 0, 0)
    );
    while let Ok((level, line)) = lines.try_recv() {
        assert!(
            !line.contains("session record is incomplete")
                && !line.contains("session record fell behind"),
            "{line}"
        );
        if line.contains("session record caught up") {
            assert_eq!(level, tracing::Level::INFO);
            if held_history {
                let receipts = recoveries.try_recv().expect("writer receipts at recovery");
                assert_eq!(receipts, cut.events[1..]);
            }
            assert_saved_turn(&cut, &input, ITEMS);
            caught_up += 1;
        }
    }
    assert_eq!(caught_up, 1);
    assert!(recoveries.try_recv().is_err());
    eprintln!(
        "{fault:?}: {} of {} events, caught_up={caught_up}",
        cut.events.len(),
        ITEMS + 2
    );
    assert_saved_turn(&cut, &input, ITEMS);
    for (index, event) in cut.events.iter().enumerate() {
        assert_eq!(event.event_number, u64::try_from(index + 1).unwrap());
    }
}
