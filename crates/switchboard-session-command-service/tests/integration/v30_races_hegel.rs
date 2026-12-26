//! V30 (R64, R65, R66, R67, R68, R69, R70, R72, R74): generated schedules of prompts, steers,
//! explicit starts, queue changes (delete, pull back, send now, resume), interrupts, turn ends,
//! out-of-order sends and a withdrawn sender, against a made-up agent.
//!
//! The test keeps its own reference model: the waiting list in FIFO order with each entry's
//! sender and pause, every request the agent should have been handed in order, and the senders
//! whose drive was withdrawn. After every step the real waiting list equals the model's, the
//! agent was handed exactly the model's requests in the model's order, no request reached it
//! twice, text only went into the turn running when it arrived, a stop only reached the turn it
//! names, no request a withdrawn sender left waiting ever reached the agent, and the waiting
//! list equals what the events alone rebuild. Each race is counted only after its own outcome
//! was asserted, and the test fails if the campaign never reached one.

mod queue_then_change;
mod reference_model;

use crate::queue_hold_steps::{Edit, HOLDS, HeldPrompt, Hold, HoldStep, idle_progress};
use crate::r67_r66_bodies_and_bytes::QueueFault;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;

use hegel::generators as gs;
use switchboard_session_calls::{CommandAction, CommandEnding, CommandResponse, QueueChange};
use switchboard_session_log::{QueueChangeKind, WaitingState};
use switchboard_session_payloads::{CommandRefusalCode, TurnId};
use workspace_ids::RequestId;

use self::queue_then_change::QueuedRace;
use self::reference_model::{Dispatch, ModelEntry, ReferenceModel};
use crate::support::command_rig::{
    Rig, TestSession, auto, driver, interrupt, person, pulled_back_text, queue, start, steer,
    version, workspace,
};
use crate::support::made_up_agent::AgentCall;

/// The races the campaign is meant to reach.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Race {
    CloseWhileOwed,
    StopWhileOwed,
    StopWhileBehind,
    KnownNeighbour,
    UnknownNeighbour,
    UncertainSend,
    Held(Hold),
    SteerIntoRunning,
    SteerRefusedTurnEnded,
    InterruptStaleRefused,
    /// A turn end ran the model's FIFO head while two or more entries could run.
    QueuedDispatchedFifo,
    ParkedAfterInterrupt,
    /// A withdrawn sender's waiting prompt held at effect, never handed to the agent.
    WithdrawnNotDelivered,
    DeniedAtDispatch,
    OutOfOrderRefused,
    /// A delete naming an entry that had left the queue for the agent.
    DeleteLostToClaim,
    SendNowReleased,
    PulledBackFromQueue,
    ExplicitStartStarted,
}

const RACES: [Race; 18] = [
    Race::CloseWhileOwed,
    Race::StopWhileOwed,
    Race::StopWhileBehind,
    Race::KnownNeighbour,
    Race::UnknownNeighbour,
    Race::UncertainSend,
    Race::SteerIntoRunning,
    Race::SteerRefusedTurnEnded,
    Race::InterruptStaleRefused,
    Race::QueuedDispatchedFifo,
    Race::ParkedAfterInterrupt,
    Race::WithdrawnNotDelivered,
    Race::DeniedAtDispatch,
    Race::OutOfOrderRefused,
    Race::DeleteLostToClaim,
    Race::SendNowReleased,
    Race::PulledBackFromQueue,
    Race::ExplicitStartStarted,
];

/// How often the campaign reached each race.
#[derive(Default)]
struct ReachTracker {
    reached: Mutex<BTreeMap<Race, u64>>,
}

impl ReachTracker {
    /// Counts `race`; called only after the race's outcome was asserted.
    fn hit(&self, race: Race) {
        *self
            .reached
            .lock()
            .expect("tracker")
            .entry(race)
            .or_default() += 1;
    }

    fn counts(&self) -> BTreeMap<Race, u64> {
        let reached = self.reached.lock().expect("tracker");
        RACES
            .iter()
            .copied()
            .chain(HOLDS.map(Race::Held))
            .map(|race| (race, reached.get(&race).copied().unwrap_or_default()))
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Auto,
    SteerRunning,
    SteerStale,
    ExplicitStart,
    Queue { by_withdrawn: bool },
    InterruptRunning,
    InterruptStale,
    EndTurn,
    TurnBeginsElsewhere,
    Delete { pick: u8 },
    PullBack { pick: u8 },
    SendNow { pick: u8 },
    Resume,
    Withdraw { only_when_waiting: bool, deny: bool },
    OutOfOrder,
}

#[derive(Clone, Copy, Debug)]
enum DrawnStep {
    Fault(QueueFault),
    Hold(HoldStep),
    Edit(Edit),
    Restart,
    Reconnect,
    Close,
    Reopen,
    Archive,
    Single(Step),
    QueueThenChange { change: QueuedRace },
}

fn draw_step(case: &hegel::TestCase) -> DrawnStep {
    let pick = |case: &hegel::TestCase| case.draw(gs::integers::<u8>().max_value(15));
    let queue_then_change = |change| DrawnStep::QueueThenChange { change };
    let step = match case.draw(gs::integers::<u8>().max_value(49)) {
        0 => Step::Auto,
        1 => Step::SteerRunning,
        2 => Step::SteerStale,
        3..=5 => Step::Queue {
            by_withdrawn: false,
        },
        6..=8 => Step::Queue { by_withdrawn: true },
        9 => Step::InterruptRunning,
        10 => Step::InterruptStale,
        11..=13 | 23 => Step::EndTurn,
        14 => Step::TurnBeginsElsewhere,
        15 | 24 | 29 => Step::Delete { pick: pick(case) },
        16 => Step::PullBack { pick: pick(case) },
        17 => Step::SendNow { pick: pick(case) },
        18 => Step::Resume,
        // An early unconditional withdrawal tests admission but prevents this sender
        // from queuing for the rest of the schedule. Favor the R70 effect check.
        19 => Step::Withdraw {
            deny: case.draw(gs::booleans()),
            only_when_waiting: false,
        },
        20 | 25..=28 => Step::Withdraw {
            deny: case.draw(gs::booleans()),
            only_when_waiting: true,
        },
        21 => Step::OutOfOrder,
        30 | 31 => return queue_then_change(QueuedRace::PullBack),
        32 | 33 => return queue_then_change(QueuedRace::SendNow),
        34 | 35 => return queue_then_change(QueuedRace::DeleteAfterClaim),
        36 | 37 => return queue_then_change(QueuedRace::WithdrawWhileWaiting),
        38..=41 => return DrawnStep::Hold(HoldStep::draw(case)),
        42 => return DrawnStep::Edit(Edit::Delete),
        43 => return DrawnStep::Edit(Edit::Pull),
        44 => return DrawnStep::Edit(Edit::Send),
        45 => return DrawnStep::Restart,
        46 => return DrawnStep::Reconnect,
        47 => return DrawnStep::Close,
        48 => return DrawnStep::Reopen,
        49 => return DrawnStep::Archive,
        _ => Step::ExplicitStart,
    };
    DrawnStep::Single(step)
}

fn race_campaign(case: hegel::TestCase, reach: &ReachTracker) {
    let count = case.draw(gs::integers::<usize>().min_value(6).max_value(28));
    let opening = case.draw(gs::sampled_from(vec![
        Step::ExplicitStart,
        Step::Auto,
        Step::TurnBeginsElsewhere,
        Step::Queue {
            by_withdrawn: false,
        },
    ]));
    let fault_at = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let steps = std::iter::once(DrawnStep::Single(opening))
        .chain((1..count).flat_map(|index| {
            let fault = (index == fault_at).then(|| DrawnStep::Fault(QueueFault::draw(&case)));
            let step = draw_step(&case);
            let send = matches!(step,DrawnStep::Hold(hold) if hold.kind==Hold::Uncertain)
                .then_some(DrawnStep::Edit(Edit::Send));
            fault.into_iter().chain([step]).chain(send)
        }))
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(run_schedule(steps, reach));
}

/// The parties of one schedule.
struct Schedule {
    rig: Rig,
    session: TestSession,
    sender: switchboard_session_ports::VerifiedReadPrincipal,
    withdrawn_sender: switchboard_session_ports::VerifiedReadPrincipal,
    holds: Vec<HeldPrompt>,
    archived: bool,
    model: ReferenceModel,
    ended_turns: Vec<TurnId>,
    outside: u32,
}

async fn run_schedule(steps: Vec<DrawnStep>, reach: &ReachTracker) {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("raced", Some(&shared)).await;
    let mut schedule = Schedule {
        rig,
        session,
        sender: driver(person(2), &shared),
        withdrawn_sender: driver(person(3), &shared),
        holds: Vec::new(),
        archived: false,
        model: ReferenceModel::default(),
        ended_turns: Vec::new(),
        outside: 0,
    };
    let mut closed = false;
    for step in steps {
        if closed
            && !matches!(
                step,
                DrawnStep::Reopen | DrawnStep::Restart | DrawnStep::Archive
            )
        {
            continue;
        }
        match step {
            DrawnStep::Fault(fault) => {
                schedule.queue_fault(fault, reach).await;
            }
            DrawnStep::Hold(hold) => {
                if (hold.kind == Hold::Withdrawn
                    && schedule.holds.iter().any(|h| h.kind == Hold::Withdrawn))
                    || schedule.model.queue.len() + schedule.holds.len() > 29
                {
                    continue;
                }
                let held = Box::pin(hold.exercise(&schedule.rig, &schedule.session)).await;
                if held.called() {
                    schedule.model.delivered.push(held.id.clone());
                }
                schedule.model.pause_all();
                schedule.model.queued_history.push(held.neighbour.clone());
                schedule.model.queue.push_back(ModelEntry {
                    request: held.neighbour.clone(),
                    sender: person(1),
                    paused: true,
                });
                schedule.holds.push(held);
                check_invariants(&schedule).await;
                reach.hit(Race::Held(hold.kind));
            }
            DrawnStep::Edit(edit) => {
                if let Some(entry) = schedule
                    .holds
                    .iter_mut()
                    .find(|h| !h.removed && (edit != Edit::Send || h.kind == Hold::Uncertain))
                {
                    entry.edit(&schedule.rig, &schedule.session, edit).await;
                    if edit == Edit::Send {
                        reach.hit(Race::UncertainSend);
                    }
                }
            }
            DrawnStep::Close => {
                let result = schedule
                    .ending(&schedule.rig.new_request_id(), CommandAction::CloseSession)
                    .await;
                assert!(matches!(result, CommandEnding::Closed { .. }));
                schedule.model.pause_all();
                closed = true;
            }
            DrawnStep::Reopen if closed => {
                let result = schedule
                    .ending(&schedule.rig.new_request_id(), CommandAction::ReopenSession)
                    .await;
                assert!(matches!(result, CommandEnding::Reopened { .. }));
                schedule.rig.agent.set_loaded(true);
                closed = false;
            }
            DrawnStep::Reopen => continue,
            DrawnStep::Archive => {
                assert!(matches!(
                    schedule
                        .ending(
                            &schedule.rig.new_request_id(),
                            CommandAction::ArchiveSession
                        )
                        .await,
                    CommandEnding::Archived { .. }
                ));
                for entry in &schedule.model.queue {
                    assert_eq!(
                        schedule
                            .rig
                            .writer
                            .receipt(&schedule.session.key, entry.request.as_str())
                            .await
                            .expect("read")
                            .expect("archived receipt")
                            .refusal,
                        Some(CommandRefusalCode::SessionArchived)
                    );
                }
                schedule.archived = true;
                schedule.model.queue.clear();
                check_invariants(&schedule).await;
                break;
            }
            DrawnStep::Restart | DrawnStep::Reconnect => {
                if matches!(step, DrawnStep::Restart) {
                    use switchboard_session_command_service::{CommandAgentPort, TurnEnding};
                    schedule.rig = Box::pin(schedule.rig.restart()).await;
                    let last = schedule
                        .rig
                        .agent
                        .live_state(&schedule.session.key)
                        .await
                        .and_then(|live| live.last_ended);
                    schedule
                        .model
                        .restart(matches!(last, Some((_, TurnEnding::Cancelled))));
                } else {
                    use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
                    schedule.rig.feed.link_lost();
                    crate::support::authority_feed::sync(
                        &schedule.rig.feed,
                        crate::support::authority_feed::snapshot(
                            switchboard_session_ports::test_support::fixture_feed_epoch(),
                        ),
                    );
                }
                for sender in &schedule.model.revoked_senders {
                    schedule.rig.gate.record_person(
                        sender,
                        2,
                        Some(!schedule.model.denied.contains(sender)),
                    );
                }
            }
            DrawnStep::Single(step) => schedule.run_checked(step, reach).await,
            DrawnStep::QueueThenChange { change } => {
                schedule.queue_then_change(change, reach).await
            }
        }
        if !matches!(
            step,
            DrawnStep::Single(_)
                | DrawnStep::QueueThenChange { .. }
                | DrawnStep::Hold(_)
                | DrawnStep::Fault(_)
        ) {
            check_invariants(&schedule).await;
        }
    }
}

impl Schedule {
    async fn run_checked(&mut self, step: Step, reach: &ReachTracker) {
        self.run(step, reach).await;
        check_invariants(self).await;
    }

    async fn ending(&self, request: &RequestId, action: CommandAction) -> CommandEnding {
        self.rig
            .ending(
                &self.sender,
                self.rig.command(&self.session, request, action),
            )
            .await
    }

    async fn run(&mut self, step: Step, reach: &ReachTracker) {
        let request = self.rig.new_request_id();
        let running = self.rig.agent.running();
        match step {
            Step::Auto => {
                let ending = self.ending(&request, auto("auto")).await;
                match &running {
                    Some(turn) => assert!(
                        matches!(&ending, CommandEnding::Steered { turn_id, .. } if turn_id == turn),
                        "auto steers the running turn (R74): {ending:?}"
                    ),
                    None => assert!(
                        matches!(ending, CommandEnding::Started { .. }),
                        "auto starts on an idle session (R74): {ending:?}"
                    ),
                }
                if running.is_none() {
                    self.model.direct_start();
                }
                self.model.delivered.push(request);
            }
            Step::SteerRunning => {
                if let Some(turn) = &running {
                    let ending = self.ending(&request, steer("mid", turn)).await;
                    assert!(
                        matches!(&ending, CommandEnding::Steered { turn_id, .. } if turn_id == turn),
                        "{ending:?}"
                    );
                    self.model.delivered.push(request);
                    reach.hit(Race::SteerIntoRunning);
                }
            }
            Step::SteerStale => {
                if let Some(stale) = self.ended_turns.last().cloned() {
                    let ending = self.ending(&request, steer("late", &stale)).await;
                    let expected = if running.is_some() {
                        CommandRefusalCode::TurnEnded
                    } else {
                        CommandRefusalCode::NoRunningTurn
                    };
                    assert!(
                        matches!(ending, CommandEnding::Refused { reason, .. } if reason == expected),
                        "a steer to an ended turn never becomes a turn (R65): {ending:?}"
                    );
                    reach.hit(Race::SteerRefusedTurnEnded);
                }
            }
            Step::ExplicitStart => {
                let idle = self.rig.idle_state(&self.session).await;
                let ending = self.ending(&request, start("explicit", idle)).await;
                if running.is_some() {
                    assert!(
                        matches!(
                            ending,
                            CommandEnding::Refused {
                                reason: CommandRefusalCode::TurnRunning,
                                ..
                            }
                        ),
                        "an explicit start never acts over a running turn (R64): {ending:?}"
                    );
                } else {
                    assert!(
                        matches!(ending, CommandEnding::Started { .. }),
                        "{ending:?}"
                    );
                    self.model.delivered.push(request);
                    self.model.direct_start();
                    reach.hit(Race::ExplicitStartStarted);
                }
            }
            Step::Queue { by_withdrawn } => {
                self.queue(request, by_withdrawn, running.is_some()).await
            }
            Step::InterruptRunning => {
                if let Some(turn) = &running {
                    let ending = self.ending(&request, interrupt(turn)).await;
                    assert!(
                        matches!(&ending, CommandEnding::StopRequested { turn_id, .. } if turn_id == turn),
                        "{ending:?}"
                    );
                    let ended = self.rig.agent.end_turn().expect("the named turn ran");
                    self.rig.service.turn_ended(&self.session.key, &ended).await;
                    self.ended_turns.push(ended);
                    self.model.pause_all();
                    assert_waiting_matches(self).await;
                    if !self.model.queue.is_empty() {
                        reach.hit(Race::ParkedAfterInterrupt);
                    }
                }
            }
            Step::InterruptStale => {
                if let Some(stale) = self.ended_turns.last().cloned() {
                    let ending = self.ending(&request, interrupt(&stale)).await;
                    assert!(
                        matches!(
                            ending,
                            CommandEnding::Refused {
                                reason: CommandRefusalCode::TurnAlreadyEnded,
                                ..
                            }
                        ),
                        "a stop never reaches a turn it does not name (R68): {ending:?}"
                    );
                    reach.hit(Race::InterruptStaleRefused);
                }
            }
            Step::EndTurn => {
                if let Some(turn) = self.rig.agent.end_turn() {
                    let calls_before = self.rig.agent.call_count();
                    self.rig.service.turn_ended(&self.session.key, &turn).await;
                    self.ended_turns.push(turn);
                    let dispatch = self.model.dispatch(None);
                    self.assert_dispatch(&dispatch, calls_before, reach).await;
                    if dispatch.started.is_some() && dispatch.runnable >= 2 {
                        reach.hit(Race::QueuedDispatchedFifo);
                    }
                }
            }
            Step::TurnBeginsElsewhere => {
                if running.is_none() {
                    self.outside += 1;
                    self.rig
                        .agent
                        .begin_turn(format!("outside-{}", self.outside).parse().expect("turn"));
                }
            }
            Step::Delete { pick } => {
                self.change_picked(QueueChangeKind::Delete, request, pick, reach)
                    .await
            }
            Step::PullBack { pick } => {
                self.change_picked(QueueChangeKind::PullBack, request, pick, reach)
                    .await
            }
            Step::SendNow { pick } => {
                self.change_picked(QueueChangeKind::SendNow, request, pick, reach)
                    .await
            }
            Step::Resume => {
                let calls_before = self.rig.agent.call_count();
                let ending = self.ending(&request, CommandAction::ResumeQueue).await;
                assert!(
                    matches!(
                        ending,
                        CommandEnding::QueueChanged {
                            change: QueueChange::Resumed,
                            ..
                        }
                    ),
                    "{ending:?}"
                );
                self.model.resume_all();
                if running.is_none() {
                    let dispatch = self.model.dispatch(None);
                    self.assert_dispatch(&dispatch, calls_before, reach).await;
                }
            }
            Step::Withdraw {
                only_when_waiting,
                deny,
            } => {
                let withdrawn = person(3);
                if only_when_waiting
                    && !self
                        .model
                        .queue
                        .iter()
                        .any(|entry| entry.sender == withdrawn)
                {
                    return;
                }
                if !self.model.revoked_senders.contains(&withdrawn) {
                    if deny {
                        self.rig.gate.record_person(&withdrawn, 2, Some(false));
                        self.model.denied.insert(withdrawn.clone());
                    } else {
                        self.rig.gate.advance_person_revision(&withdrawn, 2);
                    }
                    self.model.revoke(&withdrawn);
                }
            }
            Step::OutOfOrder => {
                let mut ahead = self.rig.command(&self.session, &request, auto("ahead"));
                ahead.sender_sequence = std::num::NonZeroU64::new(5);
                let ending = self.rig.ending(&self.sender, ahead).await;
                assert!(
                    matches!(
                        ending,
                        CommandEnding::Refused {
                            reason: CommandRefusalCode::OutOfOrder,
                            expected_sequence: Some(1),
                            ..
                        }
                    ),
                    "a gap is named, not held (R69): {ending:?}"
                );
                reach.hit(Race::OutOfOrderRefused);
            }
        }
    }

    async fn queue(&mut self, request: RequestId, by_withdrawn: bool, running: bool) {
        let (principal, sender) = if by_withdrawn {
            (&self.withdrawn_sender, person(3))
        } else {
            (&self.sender, person(2))
        };
        let response = self
            .rig
            .submit(
                principal,
                self.rig.command(&self.session, &request, queue("waits")),
            )
            .await;
        if self.model.revoked_senders.contains(&sender) {
            assert!(
                matches!(response, CommandResponse::Refused),
                "a sender who may no longer drive is refused at admission (R70): {response:?}"
            );
            self.model.never_deliverable.insert(request);
            return;
        }
        let CommandResponse::Answered { ending, .. } = response else {
            panic!("a driver's queued prompt is answered: {response:?}");
        };
        self.model.queued_history.push(request.clone());
        if self.model.idle_now(running) {
            assert!(
                matches!(ending, CommandEnding::Started { .. }),
                "R66: a queued prompt on an idle session with nothing waiting starts: {ending:?}"
            );
            self.model.delivered.push(request);
        } else {
            assert!(matches!(ending, CommandEnding::Queued { .. }), "{ending:?}");
            let paused = self.model.parks_new_entry();
            self.model.queue.push_back(ModelEntry {
                request,
                sender,
                paused,
            });
        }
    }

    async fn change_picked(
        &mut self,
        kind: QueueChangeKind,
        request: RequestId,
        pick: u8,
        reach: &ReachTracker,
    ) {
        if let Some(target) = self.model.pick_target(pick) {
            self.change(kind, request, target, reach).await;
        }
    }

    /// A delete, pull-back or send-now naming `target` and its current version (R67).
    async fn change(
        &mut self,
        kind: QueueChangeKind,
        request: RequestId,
        target: RequestId,
        reach: &ReachTracker,
    ) {
        let running = self.rig.agent.running().is_some();
        let current = self
            .rig
            .waiting(&self.session)
            .await
            .into_iter()
            .find(|entry| entry.request_id == target)
            .map_or(1, |entry| entry.version);
        let (target_request_id, expected_version) = (target.clone(), version(current));
        let action = match kind {
            QueueChangeKind::Delete => CommandAction::DeleteQueued {
                target_request_id,
                expected_version,
            },
            QueueChangeKind::PullBack => CommandAction::PullBackQueued {
                target_request_id,
                expected_version,
            },
            QueueChangeKind::SendNow => CommandAction::SendQueuedNow {
                target_request_id,
                expected_version,
            },
        };
        let calls_before = self.rig.agent.call_count();
        let ending = self.ending(&request, action).await;
        if self.model.waits(&target) {
            match (kind, ending) {
                (
                    QueueChangeKind::Delete,
                    CommandEnding::QueueChanged {
                        change: QueueChange::Deleted,
                        ..
                    },
                ) => self.model.remove(&target),
                (
                    QueueChangeKind::PullBack,
                    CommandEnding::QueueChanged {
                        change: QueueChange::PulledBack { parts },
                        ..
                    },
                ) => {
                    assert_eq!(
                        parts,
                        pulled_back_text("waits"),
                        "the entry's prompt comes back whole"
                    );
                    self.model.remove(&target);
                    reach.hit(Race::PulledBackFromQueue);
                }
                (
                    QueueChangeKind::SendNow,
                    CommandEnding::QueueChanged {
                        change: QueueChange::Released,
                        ..
                    },
                ) => {
                    self.model.release(&target);
                    if !running {
                        let dispatch = self.model.dispatch(Some(&target));
                        self.assert_dispatch(&dispatch, calls_before, reach).await;
                    }
                    reach.hit(Race::SendNowReleased);
                }
                (step, ending) => panic!("{step:?} of a waiting entry: {ending:?}"),
            }
        } else if self.model.delivered.contains(&target) {
            assert!(
                matches!(&ending, CommandEnding::AlreadyPlaced { target_request_id } if *target_request_id == target),
                "a change loses to the delivery and says where it stands (R67): {ending:?}"
            );
            if matches!(kind, QueueChangeKind::Delete)
                && self.model.dispatched_from_queue.contains(&target)
            {
                reach.hit(Race::DeleteLostToClaim);
            }
        } else {
            assert!(
                matches!(
                    ending,
                    CommandEnding::Refused {
                        reason: CommandRefusalCode::UnknownEntry,
                        ..
                    }
                ),
                "an entry that left without running is unknown: {ending:?}"
            );
        }
    }

    /// The agent was handed exactly the model's pick since `calls_before`, and each withdrawn
    /// entry the model held was paused at effect and never handed on.
    async fn assert_dispatch(
        &self,
        dispatch: &Dispatch,
        calls_before: usize,
        reach: &ReachTracker,
    ) {
        let started: Vec<RequestId> = self
            .rig
            .agent
            .calls()
            .iter()
            .skip(calls_before)
            .filter_map(|call| match call {
                AgentCall::Start { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            started,
            dispatch.started.iter().cloned().collect::<Vec<_>>(),
            "the waiting prompt that runs is the model's FIFO head (R66)"
        );
        for held in &dispatch.held {
            let receipt = self
                .rig
                .writer
                .receipt(&self.session.key, held.as_str())
                .await
                .expect("receipt")
                .expect("the held entry is on record");
            assert_eq!(
                receipt.state,
                switchboard_session_payloads::CommandReceiptState::Paused,
                "R70: paused at effect"
            );
            assert_eq!(self.rig.agent.prompt_calls_for(held), 0);
            if self.model.blocked.contains(held) {
                assert!(
                    self.rig
                        .waiting(&self.session)
                        .await
                        .iter()
                        .any(|e| e.request_id == *held
                            && e.hold_reason
                                == Some(
                                    switchboard_session_payloads::WaitingReason::SenderMayNotDrive
                                ))
                );
                reach.hit(Race::DeniedAtDispatch);
            }
            reach.hit(Race::WithdrawnNotDelivered);
        }
    }
}

async fn assert_waiting_matches(schedule: &Schedule) {
    let waiting: Vec<(RequestId, bool)> = schedule
        .rig
        .waiting(&schedule.session)
        .await
        .into_iter()
        .filter(|entry| {
            !schedule
                .holds
                .iter()
                .any(|hold| hold.id == entry.request_id)
        })
        .map(|entry| (entry.request_id, entry.state == WaitingState::Paused))
        .collect();
    let expected: Vec<(RequestId, bool)> = schedule
        .model
        .queue
        .iter()
        .map(|entry| (entry.request.clone(), entry.paused))
        .collect();
    assert_eq!(
        waiting, expected,
        "the waiting list and its pauses are the model's, first in first out"
    );
}

async fn check_invariants(schedule: &Schedule) {
    let rig = &schedule.rig;
    let current = rig.waiting(&schedule.session).await;
    idle_progress(rig, &current);
    for held in &schedule.holds {
        held.check(rig, &schedule.session, &current, schedule.archived)
            .await;
    }
    let calls = rig.agent.calls();
    let mut handed: Vec<RequestId> = Vec::new();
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
            handed.push(request.clone());
        }
    }
    let distinct: HashSet<&RequestId> = handed.iter().collect();
    assert_eq!(
        distinct.len(),
        handed.len(),
        "no request reaches the agent twice: {handed:?}"
    );
    assert_eq!(
        handed, schedule.model.delivered,
        "the agent was handed exactly the model's requests, in order"
    );
    for request in &schedule.model.never_deliverable {
        assert_eq!(
            rig.agent.prompt_calls_for(request),
            0,
            "a withdrawn sender's waiting prompt never reaches the agent (R70)"
        );
    }
    assert_waiting_matches(schedule).await;
    let waiting: Vec<_> = rig
        .waiting(&schedule.session)
        .await
        .into_iter()
        .map(|entry| {
            (
                entry.request_id,
                entry.version,
                entry.state,
                entry.hold_reason,
            )
        })
        .collect();
    let rebuilt: Vec<_> = rig
        .rebuilt(&schedule.session)
        .await
        .into_iter()
        .map(|entry| {
            (
                entry.request_id,
                entry.version,
                entry.state,
                entry.hold_reason,
            )
        })
        .collect();
    assert_eq!(
        waiting, rebuilt,
        "the waiting list equals what the events rebuild (R72)"
    );
}

#[test]
fn explicit_start_from_a_fresh_idle_session_starts_a_turn() {
    let reach = ReachTracker::default();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(run_schedule(
            vec![DrawnStep::Single(Step::ExplicitStart)],
            &reach,
        ));
    assert_eq!(reach.counts().get(&Race::ExplicitStartStarted), Some(&1));
}

#[test]
fn generated_races_never_misdirect_text_or_stops_and_reach_every_race() {
    use std::hash::{BuildHasher, RandomState};
    let reach = ReachTracker::default();
    let seed = RandomState::new().hash_one("v30 races");
    eprintln!("v30 races seed={seed:#x}");
    hegel::Hegel::new(|case| race_campaign(case, &reach))
        .settings(hegel::Settings::new().test_cases(120).seed(Some(seed)))
        .run();
    let counts = reach.counts();
    eprintln!("V30 campaign reachability: {counts:?}");
    for (race, reached) in &counts {
        assert!(
            *reached > 0,
            "the campaign never reached {race:?}: {counts:?}"
        );
    }
}
