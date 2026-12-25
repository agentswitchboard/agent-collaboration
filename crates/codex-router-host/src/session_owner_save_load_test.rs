//! The same seeded workload runs on each side of the carrier change.
use super::*;
use futures_util::{FutureExt, future::join_all};
use hegel::generators as gs;
use std::time::Duration;
use switchboard_session_payloads::{AssistantBody, ItemBody};

// Each answer is one StreamFlush with a typed opening and finish.
const STEPS_PER_SECOND: usize = 10;
const SESSIONS: usize = 3;

#[derive(Debug, Default)]
struct Totals {
    rounds: usize,
    sessions: usize,
    lost_sessions: usize,
    lost_prompts: usize,
    blocked_events: usize,
    missing_items: usize,
    duplicate_items: usize,
    expected_items: usize,
    ended_inside: usize,
    ended_after: usize,
}

#[derive(Clone, Copy)]
struct Schedule {
    events_per_second: usize,
    finish_before_release: bool,
}

struct Turn {
    schedule: Schedule,
    sent: usize,
    blocked: bool,
    events: provider_session_machines::harness_lifecycle::SessionLifecyclePort,
    target: SessionRef,
    owner: Arc<SessionOwnerAddress>,
    input: OwnerInput,
    terminal: oneshot::Receiver<OwnedSettlement>,
}

async fn start_turn(setup: &mut ScriptedSession, schedule: Schedule) -> Turn {
    let target = setup.target.clone();
    let owner = setup.owner();
    let mut live = attach_after_load(setup).await;
    let (input, caller) = setup.start_watcher_turn(&owner).await;
    assert_eq!(caller.accepted.await.unwrap(), InputAcceptance::Started);
    setup
        .observe(|event| matches!(event, ScriptObservation::PromptTaken(_)))
        .await;
    while !matches!(live.next_event().await, SessionEvent::TurnStarted { .. }) {}
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    Turn {
        schedule,
        sent: 0,
        blocked: false,
        events: setup.script.run_events(incarnation).unwrap(),
        target,
        owner,
        input,
        terminal: caller.terminal,
    }
}

// Check that the owner still accepts commands, then pace the event FIFO
// independently. A priority cancel can overtake already accepted events.
async fn owner_responds(turn: &Turn) -> bool {
    match turn
        .owner
        .admit(SessionOwnerCommand::CancelTurn {
            generation: turn.input.generation,
            turn: fixed_turn(2),
        })
        .await
    {
        Err(OwnerDoorError::Refused { .. }) => {
            turn.owner.drain_events_for_test().await;
            true
        }
        Err(
            OwnerDoorError::OwnerStopped
            | OwnerDoorError::Mailbox(
                switchboard_harness_controller::OwnerMailboxUnavailable::Stopped,
            ),
        ) => false,
        other => panic!("unexpected mailbox decision: {other:?}"),
    }
}

async fn send_step(turn: &mut Turn, step: usize) {
    let due = step * turn.schedule.events_per_second / STEPS_PER_SECOND;
    if turn.blocked || turn.sent == due || turn.owner.snapshots().has_changed().is_err() {
        return;
    }
    while turn.sent < due {
        let mut send = turn.events.send(answer_item(&turn.input, turn.sent));
        let result = match send.as_mut().now_or_never() {
            Some(result) => result,
            None => {
                if !owner_responds(turn).await {
                    return;
                }
                let Some(result) = send.now_or_never() else {
                    turn.blocked = true;
                    return;
                };
                result
            }
        };
        if let Err(reason) = result {
            assert!(
                turn.owner.snapshots().has_changed().is_err(),
                "live stream refused: {reason:?}"
            );
            return;
        }
        turn.sent += 1;
    }
    // Pace all owners on the same clock, including at the 10 s deadline.
    let _responded = owner_responds(turn).await;
}

async fn queue_terminal(setup: &ScriptedSession, turn: &Turn) -> bool {
    if turn.owner.snapshots().has_changed().is_err() {
        return false;
    }
    let incarnation = turn.owner.snapshots().borrow().owner.incarnation;
    let answered = setup
        .script
        .finish_prompt(incarnation)
        .expect("live prompt");
    assert_eq!(answered.input_id, turn.input.input);
    let _responded = owner_responds(turn).await;
    true
}

async fn finish_turn(
    setup: &ScriptedSession,
    mut turn: Turn,
    expected: usize,
    ended_inside: bool,
) -> (SessionRef, OwnerInput, bool, bool, bool) {
    let incarnation = turn.owner.snapshots().borrow().owner.incarnation;
    // A blocked reader must finish its backlog before it can pass on the answer.
    let ended_after = if ended_inside {
        false
    } else {
        while turn.sent < expected && turn.owner.snapshots().has_changed().is_ok() {
            if let Err(reason) = turn.events.send(answer_item(&turn.input, turn.sent)).await {
                assert!(
                    turn.owner.snapshots().has_changed().is_err(),
                    "live stream refused: {reason:?}"
                );
                break;
            }
            turn.sent += 1;
        }
        queue_terminal(setup, &turn).await
    };
    let Turn {
        target,
        owner,
        input,
        terminal,
        events,
        ..
    } = turn;
    let outcome = within_steps(250_000, "session prompt settlement", terminal).await;
    let confirmed = matches!(outcome, Ok(OwnedSettlement { saved: true, reply: SessionOwnerReply::PromptCompleted { input: ref exact, ref completion }, .. })
        if exact == &input && completion.stop_reason == StopReason::EndTurn);
    let lost = owner.snapshots().has_changed().is_err()
        || setup
            .door
            .existing(&target)
            .is_none_or(|next| next.snapshots().borrow().owner.incarnation != incarnation);
    if !lost {
        let board = ProviderIdentity::session_to_board(&target).unwrap();
        within_steps(
            250_000,
            "session marker after hold",
            script::replay_after_stream_marker(&setup.hub, &board, &events, input.generation),
        )
        .await;
    }
    (target, input, lost, confirmed, ended_after)
}

async fn run_round(stall: usize, schedules: &[Schedule], totals: &mut Totals) {
    let controls = || ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    };
    let (first, log, gate) = load_with_writer_gate(controls()).await;
    let clock = first.fixture.clock.clone();
    // The scripted harness has one fixed provider name. Distinct endpoint
    // identities keep the sessions separate on the shared writer and clock.
    let mut sessions = vec![first];
    for _ in 1..SESSIONS {
        let fixture = StoreFixture::new(clock.clone()).await;
        let target = fixture.record_session(SCRIPTED_SESSION).await;
        sessions.push(start_recorded_session(fixture, target, &log, controls()).await);
    }
    let mut turns = join_all(
        sessions
            .iter_mut()
            .zip(schedules)
            .map(|(setup, &schedule)| start_turn(setup, schedule)),
    )
    .await;
    let held = gate.hold();
    let steps = stall * STEPS_PER_SECOND;
    let tick = Duration::from_millis(1000 / u64::try_from(STEPS_PER_SECOND).unwrap());
    for step in 1..=steps {
        join_all(turns.iter_mut().map(|turn| send_step(turn, step))).await;
        if step < steps {
            clock.advance(tick).unwrap();
        }
    }
    // All scheduled events are due by the start of the final 100 ms slice.
    let ended_inside = join_all(sessions.iter().zip(&turns).map(|(setup, turn)| async move {
        turn.schedule.finish_before_release && !turn.blocked && queue_terminal(setup, turn).await
    }))
    .await;
    totals.ended_inside += ended_inside.iter().filter(|&&ended| ended).count();
    totals.blocked_events += turns.iter().filter(|turn| turn.blocked).count();
    wait_for_writer_backlog(&log).await;
    clock.advance(tick).unwrap();
    drop(held);
    let finished = join_all(sessions.iter().zip(turns).zip(ended_inside).map(
        |((setup, turn), ended)| {
            let expected = stall * turn.schedule.events_per_second;
            finish_turn(setup, turn, expected, ended)
        },
    ))
    .await;
    for setup in &sessions {
        setup.door.shutdown().await;
    }

    for ((target, input, lost, confirmed, ended_after), schedule) in
        finished.into_iter().zip(schedules)
    {
        let expected = stall * schedule.events_per_second;
        totals.expected_items += expected;
        totals.ended_after += usize::from(ended_after);
        totals.sessions += 1;
        totals.lost_sessions += usize::from(lost);
        totals.lost_prompts += usize::from(!confirmed);
        let board = ProviderIdentity::session_to_board(&target).unwrap();
        let key = switchboard_session_events::session_log_key(&board);
        let cut = log.durable_cut(&key, 0).await.unwrap().unwrap();
        let mut saved = BTreeSet::new();
        for event in &cut.events {
            if let SessionLogEventPayload::ItemFinished { item } = &event.record.payload
                && let ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } = &item.body
                && !saved.insert(text.text())
            {
                totals.duplicate_items += 1;
            }
        }
        let missing = (0..expected)
            .filter(|i| !saved.contains(format!("answer-{i}").as_str()))
            .count();
        totals.missing_items += missing;
        if !lost && confirmed && missing == 0 {
            assert_saved_turn(&cut, &input, expected);
        }
    }
    totals.rounds += 1;
    gate.finish().await;
}

#[test]
fn concurrent_sessions_keep_all_items_across_varied_save_stalls() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut by_stall = BTreeMap::<usize, Totals>::new();
    // Accumulate the whole workload before comparing totals, even on the broken build.
    hegel::Hegel::new(|case| {
        let stall = case.draw(gs::integers::<usize>().min_value(1).max_value(11));
        let schedules: Vec<_> = (0..SESSIONS)
            .map(|_| Schedule {
                events_per_second: case.draw(gs::integers::<usize>().min_value(5).max_value(40)),
                finish_before_release: case.draw(gs::booleans()),
            })
            .collect();
        runtime.block_on(within_steps(
            2_000_000,
            &format!("concurrent stall of {stall}s"),
            run_round(stall, &schedules, by_stall.entry(stall).or_default()),
        ));
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(0x3309)))
    .run();
    let mut totals = Totals::default();
    for seconds in 1..=11 {
        let observed = by_stall.entry(seconds).or_default();
        eprintln!("stall={seconds}s, rates=5..40 events/s: {observed:?}");
        totals.rounds += observed.rounds;
        totals.sessions += observed.sessions;
        totals.expected_items += observed.expected_items;
        totals.lost_sessions += observed.lost_sessions;
        totals.lost_prompts += observed.lost_prompts;
        totals.blocked_events += observed.blocked_events;
        totals.missing_items += observed.missing_items;
        totals.duplicate_items += observed.duplicate_items;
        totals.ended_inside += observed.ended_inside;
        totals.ended_after += observed.ended_after;
    }
    eprintln!("multi-session save load: {totals:?}");
    assert!(totals.ended_inside > 0 && totals.ended_after > 0);
    assert!(totals.rounds >= 64 && totals.sessions == totals.rounds * SESSIONS);
    assert_eq!(totals.lost_sessions, 0);
    assert_eq!(totals.lost_prompts, 0);
    assert_eq!(totals.missing_items, 0);
    assert_eq!(totals.duplicate_items, 0);
    assert_eq!(totals.blocked_events, 0);
}
