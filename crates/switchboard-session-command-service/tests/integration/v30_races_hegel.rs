//! V30 (R64, R65, R66, R67, R68, R69, R70, R72, R74): generated schedules of prompts, steers,
//! queue changes, interrupts, turn ends, out-of-order sends and a withdrawn sender, against a
//! made-up agent. After every step: text only ever goes into the turn running when it arrived,
//! a stop only ever reaches the turn it names, no request reaches the agent twice, a withdrawn
//! sender's queued prompt is never delivered, and the waiting list equals what the events
//! alone rebuild. The campaign records how often it reached each race it is meant to reach,
//! and the test fails if any was never reached.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use hegel::generators as gs;
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_payloads::{CommandRefusalCode, TurnId};
use workspace_ids::RequestId;

use crate::support::command_rig::{
    Rig, auto, driver, interrupt, person, queue, steer, version, workspace,
};
use crate::support::made_up_agent::AgentCall;

/// How often the campaign reached each race.
#[derive(Default)]
struct ReachTracker {
    steer_into_running: AtomicU64,
    steer_refused_turn_ended: AtomicU64,
    interrupt_stale_refused: AtomicU64,
    queued_dispatched_fifo: AtomicU64,
    parked_after_interrupt: AtomicU64,
    withdrawn_not_delivered: AtomicU64,
    out_of_order_refused: AtomicU64,
    delete_lost_to_claim: AtomicU64,
}

impl ReachTracker {
    fn counts(&self) -> BTreeMap<&'static str, u64> {
        BTreeMap::from([
            (
                "steer_into_running",
                self.steer_into_running.load(Ordering::SeqCst),
            ),
            (
                "steer_refused_turn_ended",
                self.steer_refused_turn_ended.load(Ordering::SeqCst),
            ),
            (
                "interrupt_stale_refused",
                self.interrupt_stale_refused.load(Ordering::SeqCst),
            ),
            (
                "queued_dispatched_fifo",
                self.queued_dispatched_fifo.load(Ordering::SeqCst),
            ),
            (
                "parked_after_interrupt",
                self.parked_after_interrupt.load(Ordering::SeqCst),
            ),
            (
                "withdrawn_not_delivered",
                self.withdrawn_not_delivered.load(Ordering::SeqCst),
            ),
            (
                "out_of_order_refused",
                self.out_of_order_refused.load(Ordering::SeqCst),
            ),
            (
                "delete_lost_to_claim",
                self.delete_lost_to_claim.load(Ordering::SeqCst),
            ),
        ])
    }
}

fn hit(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::SeqCst);
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Auto,
    SteerRunning,
    SteerStale,
    Queue { by_withdrawn: bool },
    InterruptRunning,
    InterruptStale,
    EndTurn,
    TurnBeginsElsewhere,
    Delete,
    SendNow,
    Resume,
    Withdraw,
    OutOfOrder,
}

fn draw_step(case: &hegel::TestCase) -> Step {
    match case.draw(gs::integers::<u8>().max_value(16)) {
        0 => Step::Auto,
        1 => Step::SteerRunning,
        2 => Step::SteerStale,
        3 | 4 => Step::Queue {
            by_withdrawn: false,
        },
        5 | 6 => Step::Queue { by_withdrawn: true },
        7 => Step::InterruptRunning,
        8 => Step::InterruptStale,
        9..=11 => Step::EndTurn,
        12 => Step::TurnBeginsElsewhere,
        13 => match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => Step::Delete,
            1 => Step::SendNow,
            _ => Step::Resume,
        },
        14 | 15 => Step::Withdraw,
        _ => Step::OutOfOrder,
    }
}

#[hegel::standalone_function(test_cases = 120)]
fn race_campaign(case: hegel::TestCase, reach: &ReachTracker) {
    let count = case.draw(gs::integers::<usize>().min_value(6).max_value(28));
    let steps: Vec<Step> = (0..count).map(|_| draw_step(&case)).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(run_schedule(steps, reach));
}

async fn run_schedule(steps: Vec<Step>, reach: &ReachTracker) {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("raced", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let withdrawn_sender = driver(person(3), &shared);
    let mut withdrawn = false;
    let mut ended_turns: Vec<TurnId> = Vec::new();
    let mut withdrawn_requests: Vec<RequestId> = Vec::new();
    let mut queued_requests: Vec<RequestId> = Vec::new();
    let mut outside = 0_u32;
    for step in steps {
        let request = rig.new_request_id();
        let running = rig.agent.running();
        match step {
            Step::Auto => {
                rig.ending(&sender, rig.command(&session, &request, auto("auto")))
                    .await;
            }
            Step::SteerRunning => {
                if let Some(turn) = &running {
                    let ending = rig
                        .ending(&sender, rig.command(&session, &request, steer("mid", turn)))
                        .await;
                    if matches!(ending, CommandEnding::Steered { .. }) {
                        hit(&reach.steer_into_running);
                    }
                }
            }
            Step::SteerStale => {
                if let Some(stale) = ended_turns.last() {
                    let ending = rig
                        .ending(
                            &sender,
                            rig.command(&session, &request, steer("late", stale)),
                        )
                        .await;
                    assert!(
                        !matches!(
                            ending,
                            CommandEnding::Started { .. } | CommandEnding::Steered { .. }
                        ),
                        "a steer to an ended turn never becomes a turn: {ending:?}"
                    );
                    if matches!(
                        ending,
                        CommandEnding::Refused {
                            reason: CommandRefusalCode::TurnEnded
                                | CommandRefusalCode::NoRunningTurn,
                            ..
                        }
                    ) {
                        hit(&reach.steer_refused_turn_ended);
                    }
                    assert_eq!(rig.agent.prompt_calls_for(&request), 0);
                }
            }
            Step::Queue { by_withdrawn } => {
                let who = if by_withdrawn {
                    &withdrawn_sender
                } else {
                    &sender
                };
                rig.submit(who, rig.command(&session, &request, queue("waits")))
                    .await;
                queued_requests.push(request.clone());
                if by_withdrawn {
                    withdrawn_requests.push(request.clone());
                }
            }
            Step::InterruptRunning => {
                if let Some(turn) = &running {
                    rig.ending(&sender, rig.command(&session, &request, interrupt(turn)))
                        .await;
                    if rig.agent.end_turn().is_some() {
                        rig.service.turn_ended(&session.key, turn).await;
                        ended_turns.push(turn.clone());
                        if rig.waiting(&session).await.iter().any(|entry| {
                            entry.state == switchboard_session_log::WaitingState::Paused
                        }) {
                            hit(&reach.parked_after_interrupt);
                        }
                        assert!(
                            rig.waiting(&session).await.iter().all(|entry| {
                                entry.state == switchboard_session_log::WaitingState::Paused
                            }),
                            "after a stop the waiting prompts wait until someone sends (D37)"
                        );
                    }
                }
            }
            Step::InterruptStale => {
                if let Some(stale) = ended_turns.last() {
                    let ending = rig
                        .ending(&sender, rig.command(&session, &request, interrupt(stale)))
                        .await;
                    if matches!(
                        ending,
                        CommandEnding::Refused {
                            reason: CommandRefusalCode::TurnAlreadyEnded,
                            ..
                        }
                    ) {
                        hit(&reach.interrupt_stale_refused);
                    }
                }
            }
            Step::EndTurn => {
                if let Some(turn) = rig.agent.end_turn() {
                    let calls_before = rig.agent.call_count();
                    rig.service.turn_ended(&session.key, &turn).await;
                    ended_turns.push(turn);
                    if rig
                        .agent
                        .calls()
                        .iter()
                        .skip(calls_before)
                        .any(|call| matches!(call, AgentCall::Start { .. }))
                    {
                        hit(&reach.queued_dispatched_fifo);
                    }
                }
            }
            Step::TurnBeginsElsewhere => {
                if running.is_none() {
                    outside += 1;
                    rig.agent
                        .begin_turn(format!("outside-{outside}").parse().expect("turn"));
                }
            }
            Step::Delete | Step::SendNow => {
                // The change names a prompt the sender queued, which may since have been
                // claimed or placed: the delete then races the delivery and loses (R67).
                if let Some(target) = queued_requests.last().cloned() {
                    let current = rig
                        .waiting(&session)
                        .await
                        .into_iter()
                        .find(|entry| entry.request_id == target)
                        .map_or(1, |entry| entry.version);
                    let action = if matches!(step, Step::Delete) {
                        CommandAction::DeleteQueued {
                            target_request_id: target,
                            expected_version: version(current),
                        }
                    } else {
                        CommandAction::SendQueuedNow {
                            target_request_id: target,
                            expected_version: version(current),
                        }
                    };
                    let ending = rig
                        .ending(&sender, rig.command(&session, &request, action))
                        .await;
                    if matches!(
                        ending,
                        CommandEnding::BeingDelivered { .. } | CommandEnding::AlreadyPlaced { .. }
                    ) {
                        hit(&reach.delete_lost_to_claim);
                    }
                }
            }
            Step::Resume => {
                rig.ending(
                    &sender,
                    rig.command(&session, &request, CommandAction::ResumeQueue),
                )
                .await;
            }
            Step::Withdraw => {
                if !withdrawn {
                    withdrawn = true;
                    rig.gate.advance_person_revision(&person(3), 2);
                }
            }
            Step::OutOfOrder => {
                let mut ahead = rig.command(&session, &request, auto("ahead"));
                ahead.sender_sequence = std::num::NonZeroU64::new(5);
                let ending = rig.ending(&sender, ahead).await;
                assert!(
                    matches!(
                        ending,
                        CommandEnding::Refused {
                            reason: CommandRefusalCode::OutOfOrder,
                            expected_sequence: Some(1),
                            ..
                        }
                    ),
                    "a gap is named, not held: {ending:?}"
                );
                hit(&reach.out_of_order_refused);
            }
        }
        check_invariants(&rig, &session, withdrawn, &withdrawn_requests, reach).await;
    }
}

async fn check_invariants(
    rig: &Rig,
    session: &crate::support::command_rig::TestSession,
    withdrawn: bool,
    withdrawn_requests: &[RequestId],
    reach: &ReachTracker,
) {
    let calls = rig.agent.calls();
    let mut prompts: BTreeMap<String, usize> = BTreeMap::new();
    for call in &calls {
        match call {
            AgentCall::Steer {
                turn_id,
                running_at_call,
                ..
            } => assert_eq!(
                running_at_call.as_ref(),
                Some(turn_id),
                "text goes only into the turn running when it arrived (R65, R74)"
            ),
            AgentCall::Interrupt {
                turn_id,
                running_at_call,
            } => assert_eq!(
                running_at_call.as_ref(),
                Some(turn_id),
                "a stop reaches only the turn it names (R68)"
            ),
            AgentCall::Start {
                running_at_call, ..
            } => assert_eq!(running_at_call, &None, "no turn starts over a running one"),
            AgentCall::Restore | AgentCall::Fork { .. } => {}
        }
        if let Some(request) = call.prompt_request() {
            *prompts.entry(request.to_string()).or_default() += 1;
        }
    }
    assert!(
        prompts.values().all(|count| *count == 1),
        "no request reaches the agent twice: {prompts:?}"
    );
    if withdrawn {
        for request in withdrawn_requests {
            let receipt = rig
                .writer
                .receipt(&session.key, request.as_str())
                .await
                .expect("receipt");
            if receipt.as_ref().is_some_and(|receipt| {
                receipt.refusal == Some(CommandRefusalCode::PermissionWithdrawn)
            }) {
                hit(&reach.withdrawn_not_delivered);
                assert_eq!(rig.agent.prompt_calls_for(request), 0);
            }
        }
    }
    let waiting: Vec<_> = rig
        .waiting(session)
        .await
        .into_iter()
        .map(|entry| (entry.request_id, entry.version, entry.state))
        .collect();
    let rebuilt: Vec<_> = rig
        .rebuilt(session)
        .await
        .into_iter()
        .map(|entry| (entry.request_id, entry.version, entry.state))
        .collect();
    assert_eq!(
        waiting, rebuilt,
        "the waiting list equals what the events rebuild (R72)"
    );
}

#[test]
fn generated_races_never_misdirect_text_or_stops_and_reach_every_race() {
    let reach = ReachTracker::default();
    race_campaign(&reach);
    let counts = reach.counts();
    eprintln!("V30 campaign reachability: {counts:?}");
    for (race, reached) in &counts {
        assert!(
            *reached > 0,
            "the campaign never reached {race}: {counts:?}"
        );
    }
}
