//! The producer's successful sends define the durable prefix, including the
//! last full carrier when intake closes with a prompt still running.
use super::*;
use hegel::generators as gs;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    BeforeStop,
    DuringStop,
    QueuedAtDeadline,
    AfterIntake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release {
    BeforeStop,
    DuringStop,
    AfterIntake,
}

#[derive(Debug)]
struct Schedule {
    prefix: usize,
    waiting: usize,
    tail: usize,
    reply: Reply,
    release: Release,
}

#[tokio::test(flavor = "current_thread")]
async fn running_agent_fills_the_carrier_while_the_writer_waits_and_intake_ends() {
    within_steps(
        2_000_000,
        "running agent reaches closed intake",
        exercise(Schedule {
            prefix: 2,
            waiting: 48,
            tail: 16,
            reply: Reply::AfterIntake,
            release: Release::AfterIntake,
        }),
    )
    .await;
}

#[test]
fn generated_shutdown_orders_save_exactly_the_accepted_turn_prefix() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut coverage = [[0_usize; 3]; 4];
    hegel::Hegel::new(|case| {
        let reply = case.draw(gs::integers::<usize>().max_value(3));
        let release = case.draw(gs::integers::<usize>().max_value(2));
        let schedule = Schedule {
            prefix: case.draw(gs::integers::<usize>().max_value(4)),
            waiting: case.draw(gs::integers::<usize>().max_value(40)),
            tail: case.draw(gs::integers::<usize>().max_value(16)),
            reply: [
                Reply::BeforeStop,
                Reply::DuringStop,
                Reply::QueuedAtDeadline,
                Reply::AfterIntake,
            ][reply],
            release: [
                Release::BeforeStop,
                Release::DuringStop,
                Release::AfterIntake,
            ][release],
        };
        runtime.block_on(within_steps(
            2_000_000,
            &format!("{schedule:?}"),
            exercise(schedule),
        ));
        coverage[reply][release] += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("reply by writer release: {coverage:?}");
    assert!(
        coverage.iter().flatten().all(|count| *count > 0),
        "{coverage:?}"
    );
}

async fn exercise(schedule: Schedule) {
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
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let mut accepted = 0;
    for _ in 0..schedule.prefix {
        events.send(answer_item(&input, accepted)).await.unwrap();
        accepted += 1;
    }
    mailbox_barrier(&owner, &input).await;
    wait_for_settled_publications(&owner).await;
    let mut held = Some(gate.hold());
    for _ in 0..schedule.waiting {
        events.send(answer_item(&input, accepted)).await.unwrap();
        accepted += 1;
    }
    mailbox_barrier(&owner, &input).await;
    if schedule.release == Release::BeforeStop {
        drop(held.take());
        wait_for_settled_publications(&owner).await;
    }
    let mut stop = Box::pin(setup.door.finish_agent_work());
    if schedule.reply != Reply::BeforeStop {
        assert!(futures_util::poll!(&mut stop).is_pending());
        setup
            .fixture
            .clock
            .advance(Duration::from_millis(9_999))
            .unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert!(!setup.door.intake_ended_token_for_test().is_cancelled());
    }
    // Fill the last credits without yielding to the owner. A reply can still
    // join the FIFO behind those items, but another stream send must wait.
    for _ in 0..schedule.tail {
        let mut event = events.send(answer_item(&input, accepted));
        assert_eq!(
            futures_util::poll!(&mut event),
            std::task::Poll::Ready(Ok(()))
        );
        accepted += 1;
    }
    let mut late = events.send(answer_item(&input, accepted));
    if schedule.tail == 16 && matches!(schedule.reply, Reply::QueuedAtDeadline | Reply::AfterIntake)
    {
        assert!(futures_util::poll!(&mut late).is_pending());
    }
    if schedule.reply != Reply::AfterIntake {
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            input.input
        );
    }
    if matches!(schedule.reply, Reply::QueuedAtDeadline | Reply::AfterIntake) {
        setup
            .fixture
            .clock
            .advance(Duration::from_millis(1))
            .unwrap();
        assert!(futures_util::poll!(&mut stop).is_pending());
        assert!(setup.door.intake_ended_token_for_test().is_cancelled());
    }
    if schedule.reply == Reply::BeforeStop {
        assert!(futures_util::poll!(&mut stop).is_pending());
    }
    if schedule.release == Release::DuringStop {
        drop(held.take());
    }
    stop.await;
    assert!(owner.snapshots().has_changed().is_err());
    assert!(late.await.is_err());
    if schedule.reply == Reply::AfterIntake {
        assert_eq!(
            setup.script.finish_prompt(incarnation).unwrap().input_id,
            input.input
        );
        assert!(caller.terminal.await.is_err());
    } else if schedule.reply != Reply::QueuedAtDeadline {
        script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    }
    assert_eq!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    let stop_now = CancellationToken::new();
    let mut saves = Box::pin(setup.door.finish_saves(&stop_now));
    if held.is_some()
        && (schedule.tail + schedule.waiting > 0 || schedule.reply != Reply::AfterIntake)
    {
        assert!(futures_util::poll!(&mut saves).is_pending());
        assert!(!setup.door.shutdown_token_for_test().is_cancelled());
    }
    drop(held);
    saves.await;
    gate.finish().await;
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    if schedule.reply == Reply::AfterIntake {
        assert_saved_items(&cut, &input, accepted);
        assert_eq!(cut.events.len(), accepted + 1);
    } else {
        assert_saved_turn(&cut, &input, accepted);
    }
}
