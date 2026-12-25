//! Queue adjacent inputs without yielding, then inspect their durable turn order.
use super::*;
use futures_util::FutureExt;

#[tokio::test(flavor = "current_thread")]
async fn owner_order_text_already_queued_when_close_arrives_is_saved() {
    within_steps(
        2_000_000,
        "text before close",
        close_around_text(TextArrival::BeforeClose),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn owner_order_text_during_close_is_saved_until_the_turn_ends() {
    within_steps(
        2_000_000,
        "text during close",
        close_around_text(TextArrival::WhileClosing),
    )
    .await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextArrival {
    BeforeClose,
    WhileClosing,
}

async fn close_around_text(arrival: TextArrival) {
    let (mut setup, log, _) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let mut live = attach_after_load(&setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let operation = record_operation(
        &setup.fixture,
        &setup.target,
        ProviderOperationKind::ConversationClose,
    )
    .await;
    let mut close = Box::pin(owner.settle(
        operation,
        SessionOwnerCommand::Close {
            generation: input.generation,
            attempt: CloseAttempt(operation),
        },
    ));
    let queue_text = || {
        assert_eq!(
            events.send(answer_item(&input, 0)).now_or_never(),
            Some(Ok(()))
        );
    };
    if arrival == TextArrival::BeforeClose {
        queue_text();
    }
    // First poll enqueues Close. The owner has not run since the stream send.
    assert!(futures_util::poll!(&mut close).is_pending());
    assert!(matches!(
        owner.snapshots().borrow().lifecycle,
        SessionLifecycle::Live { .. }
    ));
    tokio::select! {
        _ = setup.observe(|event| matches!(event, ScriptObservation::CancelSent(_))) => {}
        _ = &mut close => panic!("close did not wait for the active turn"),
    }
    assert!(matches!(owner.snapshots().borrow().lifecycle,
        SessionLifecycle::Closing { generation, attempt, .. }
        if generation == input.generation && attempt == CloseAttempt(operation)));
    if arrival == TextArrival::WhileClosing {
        queue_text();
    }
    assert_eq!(
        setup.script.finish_prompt(incarnation).unwrap().input_id,
        input.input
    );
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    let closed = close.await.expect("close was admitted");
    assert!(closed.saved);
    assert!(matches!(closed.reply,
        SessionOwnerReply::CloseFinished { run, outcome: CloseOutcome::Confirmed }
        if run.generation == input.generation && run.attempt == CloseAttempt(operation)));
    setup.door.shutdown().await;
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_turn(&cut, &input, 1);
    assert_eq!(owner.save_status_for_test().lost, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn owner_order_queued_turn_end_precedes_the_next_direct_prompt() {
    within_steps(2_000_000, "answer then direct prompt", async {
        let (mut setup, log, _) = load_with_session_log(ScriptControls {
            work: ScriptedWork::HoldPromptReply,
            ..Default::default()
        })
        .await;
        let owner = setup.owner();
        let incarnation = owner.snapshots().borrow().owner.incarnation;
        let mut live = attach_after_load(&setup).await;
        let (first, first_caller) = setup.start_watcher_turn(&owner).await;
        assert_eq!(
            first_caller.accepted.await.unwrap(),
            InputAcceptance::Started
        );
        setup
            .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
            .await;
        while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
        // Reserve the next operation before enqueuing either of the competing inputs.
        let second = setup.input(&owner, fixed_turn(7)).await;
        let mut delivery = Box::pin(start_delivery(&owner, second.clone(), prompt(&second)));
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            first.input
        );
        assert!(futures_util::poll!(&mut delivery).is_pending());
        assert_eq!(
            owner.snapshots().borrow().turn,
            SessionTurn::Running { turn: first.turn }
        );

        let second_caller = delivery.await;
        assert_eq!(
            second_caller.accepted.await.unwrap(),
            InputAcceptance::Started
        );
        script::assert_prompt_end(&first, first_caller.terminal.await.unwrap());
        assert_eq!(
            owner.snapshots().borrow().turn,
            SessionTurn::Running { turn: second.turn }
        );
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            second.input
        );
        script::assert_prompt_end(&second, second_caller.terminal.await.unwrap());
        setup.door.shutdown().await;
        let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
        let key = switchboard_session_events::session_log_key(&board);
        let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
        assert_eq!(cut.events.len(), 4);
        let (pairs, _) = cut.events.as_chunks::<2>();
        for (input, [start, end]) in [first, second].into_iter().zip(pairs) {
            let expected = input.turn.0.to_string();
            assert!(
                matches!(&start.record.payload, SessionLogEventPayload::TurnStarted { turn_id }
                if turn_id.as_str() == expected)
            );
            assert!(
                matches!(&end.record.payload, SessionLogEventPayload::TurnEnded {
                turn_id, outcome: switchboard_session_log::TurnEndOutcome::Ended
            } if turn_id.as_str() == expected)
            );
        }
        assert_eq!(owner.save_status_for_test().lost, 0);
    })
    .await;
}
