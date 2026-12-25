//! Supervised task exits must report the stopped publisher's own outstanding work.
use super::*;
use crate::session_owner_preparation_fixture::ControllerPanic;
use std::time::Duration;
use tracing_subscriber::layer::SubscriberExt;

#[derive(Clone, Copy, Debug)]
enum Stop {
    Executor,
    Panic,
    Abort,
}

#[tokio::test(flavor = "current_thread")]
async fn each_replacement_reports_the_failed_tasks_publication_backlog() {
    for stop in [Stop::Executor, Stop::Panic, Stop::Abort] {
        for hold in [false, true] {
            within_steps(
                2_000_000,
                &format!("replacement {stop:?}, held={hold}"),
                observe_stop(stop, hold),
            )
            .await;
        }
    }
}

async fn observe_stop(stop: Stop, hold: bool) {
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
    let events = setup.script.run_events(incarnation).unwrap();
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    let held = hold.then(|| gate.hold());
    if hold {
        events.send(answer_item(&input, 0)).await.unwrap();
        mailbox_barrier(&owner, &input).await;
        wait_for_writer_backlog(&log).await;
        setup
            .fixture
            .clock
            .advance(Duration::from_millis(1250))
            .unwrap();
        events.send(answer_item(&input, 1)).await.unwrap();
        mailbox_barrier(&owner, &input).await;
    }
    setup
        .fixture
        .clock
        .advance(Duration::from_millis(250))
        .unwrap();
    let reason = match stop {
        Stop::Executor => {
            force_owner_failure(&owner, input.generation).await;
            "executorStopped"
        }
        Stop::Panic => {
            setup.preparation.arm_panics(&[ControllerPanic::Cancel]);
            let result = owner.cancel_turn(input.generation, input.turn).await;
            assert!(matches!(result, Err(OwnerDoorError::OwnerStopped)));
            setup.preparation.assert_panics_consumed();
            "panicked"
        }
        Stop::Abort => {
            owner.abort_registered_task_for_test();
            "cancelled"
        }
    };
    let (level, fields) = within_steps(250_000, "replacement warning", lines.recv())
        .await
        .unwrap();
    assert_eq!(level, tracing::Level::WARN);
    assert!(fields.contains("session task replaced"), "{fields}");
    assert!(
        fields.contains(SCRIPTED_SESSION) && fields.contains(reason),
        "{fields}"
    );
    let (waiting, age) = if hold { (2, 1500) } else { (0, 0) };
    assert!(
        fields.contains(&format!("waiting_publications={waiting} ")),
        "{fields}"
    );
    assert!(
        fields.contains(&format!("oldest_unsaved_ms={age} ")),
        "{fields}"
    );
    assert_ne!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    drop(held);
    let _settlement = caller.terminal.await.unwrap();
    setup.door.shutdown().await;
    gate.finish().await;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_items(&cut, &input, waiting);
    assert_eq!(
        cut.events
            .iter()
            .filter(|event| matches!(
                event.record.payload,
                SessionLogEventPayload::ItemFinished { .. }
            ))
            .count(),
        waiting
    );
    assert_eq!(setup.owner().save_status_for_test().lost, 0);
    assert!(lines.try_recv().is_err());
}
