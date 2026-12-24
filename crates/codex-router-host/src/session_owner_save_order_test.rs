//! Generated schedules through the production owner, durable publisher and session log.
use super::*;
use hegel::generators as gs;
use provider_session_machines::session_owner::PublicationGap;
use std::time::Duration;
use switchboard_session_log::TurnEndOutcome;

#[derive(Debug)]
enum Step {
    Answers(usize),
    Hold,
    Release,
    Deadline,
    Cancel,
    StaleCommand,
}

#[derive(Default, Debug)]
struct Coverage {
    histories: usize,
    slow: usize,
    refused: usize,
    late: usize,
    over_32: usize,
    cancelled: usize,
}

#[test]
fn generated_save_orders_preserve_the_owner_and_exact_durable_turn() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = Coverage::default();
    hegel::Hegel::new(|case| {
        let mut steps = Vec::new();
        let mut held = false;
        let mut cancellation_sent = false;
        let mut deadline_passed = false;
        for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)) {
            let step = match case.draw(gs::integers::<u8>().max_value(7)) {
                0 | 1 if !held => {
                    held = true;
                    Step::Hold
                }
                2 if held => {
                    held = false;
                    Step::Release
                }
                3 if held && !deadline_passed => {
                    deadline_passed = true;
                    Step::Deadline
                }
                4 if !cancellation_sent => {
                    cancellation_sent = true;
                    Step::Cancel
                }
                5 => Step::StaleCommand,
                _ => Step::Answers(case.draw(gs::integers::<usize>().min_value(1).max_value(48))),
            };
            steps.push(step);
        }
        let refuse_end = case.draw(gs::booleans());
        runtime.block_on(within_steps(
            2_000_000,
            &format!("generated save order {steps:?}, refuse_end={refuse_end}"),
            exercise(&steps, refuse_end, &mut reach),
        ));
        reach.histories += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("save schedule coverage: {reach:?}");
    assert!(
        reach.histories >= 300
            && reach.slow > 0
            && reach.refused > 0
            && reach.late > 0
            && reach.over_32 > 0
            && reach.cancelled > 0,
        "{reach:?}"
    );
}

async fn exercise(steps: &[Step], refuse_end: bool, reach: &mut Coverage) {
    let (mut setup, log, gate) = load_with_writer_gate(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let owner = setup.owner();
    let mut snapshots = owner.snapshots();
    let incarnation = snapshots.borrow().owner.incarnation;
    let events = setup.script.run_events(incarnation).unwrap();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let key = switchboard_session_events::session_log_key(&board);
    let mut live = attach_after_load(&setup).await;
    let input = setup.input(&owner, fixed_turn(1)).await;
    let caller = start_delivery(&owner, input.clone(), prompt(&input)).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}

    let mut held = None;
    let mut items = 0;
    let mut held_items = 0;
    let mut delayed = false;
    let mut backlog = false;
    let mut expired = false;
    for step in steps {
        match *step {
            Step::Answers(count) => {
                for _ in 0..count {
                    within_steps(
                        250_000,
                        "generated stream admission",
                        events.send(answer_item(&input, items)),
                    )
                    .await
                    .unwrap();
                    items += 1;
                }
                if held.is_some() {
                    mailbox_barrier(&owner, &input).await;
                    held_items += count;
                    delayed = true;
                    backlog |= held_items > 32;
                }
            }
            Step::Hold => {
                held = Some(gate.hold());
                held_items = 0;
            }
            Step::Release => drop(held.take()),
            Step::Deadline => {
                if held_items == 0 {
                    within_steps(
                        250_000,
                        "generated stream admission",
                        events.send(answer_item(&input, items)),
                    )
                    .await
                    .unwrap();
                    items += 1;
                    held_items += 1;
                    delayed = true;
                }
                mailbox_barrier(&owner, &input).await;
                wait_for_writer_backlog(&log).await;
                setup
                    .fixture
                    .clock
                    .advance(Duration::from_secs(10))
                    .unwrap();
                mailbox_barrier(&owner, &input).await;
                assert!(
                    matches!(
                        snapshots.borrow().publication,
                        PublicationStatus::Degraded {
                            reason: PublicationGap::Expired,
                            ..
                        }
                    ),
                    "{steps:?}"
                );
                expired = true;
            }
            Step::Cancel => {
                owner
                    .cancel_turn(input.generation, input.turn)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    snapshots.borrow().turn,
                    SessionTurn::Cancelling { turn: input.turn }
                );
                reach.cancelled += 1;
            }
            Step::StaleCommand => mailbox_barrier(&owner, &input).await,
        }
        assert!(
            snapshots.has_changed().is_ok(),
            "task stopped during {steps:?}"
        );
    }

    if refuse_end {
        drop(held.take());
        // Wait for all earlier items, then make this turn's end already durable.
        // The real writer rejects a second end (TurnNotOpen).
        script::replay_after_stream_marker(&setup.hub, &board, &events, input.generation).await;
        log.commit_events(
            key.clone(),
            None,
            vec![log.new_event(SessionLogEventPayload::TurnEnded {
                turn_id: input.turn.0.to_string().parse().unwrap(),
                outcome: TurnEndOutcome::Ended,
            })],
        )
        .await
        .unwrap();
        snapshots
            .wait_for(|s| s.publication == PublicationStatus::Current)
            .await
            .unwrap();
    }

    let answered = setup.script.finish_prompt(incarnation).unwrap();
    assert_eq!(answered.input_id, input.input);
    script::assert_prompt_end(&input, caller.terminal.await.unwrap());
    drop(held);
    if refuse_end {
        snapshots
            .wait_for(|s| {
                matches!(
                    s.publication,
                    PublicationStatus::Degraded {
                        reason: PublicationGap::Refused,
                        ..
                    }
                )
            })
            .await
            .unwrap();
        reach.refused += 1;
    } else {
        while !matches!(live.next_event().await, SessionEvent::TurnEnded { .. }) {}
    }
    mailbox_barrier(&owner, &input).await;
    assert_eq!(
        setup.owner().snapshots().borrow().owner.incarnation,
        incarnation
    );
    assert_eq!(snapshots.borrow().turn, SessionTurn::Idle);
    let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
    assert_saved_turn(&cut, &input, items);
    reach.slow += usize::from(delayed);
    reach.over_32 += usize::from(backlog);
    reach.late += usize::from(expired);
    setup.door.shutdown().await;
    gate.finish().await;
}
