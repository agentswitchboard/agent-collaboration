//! Draw a queue race as one operation so each change targets the prompt just queued.

use switchboard_session_log::QueueChangeKind;
use workspace_ids::RequestId;

use super::{ModelEntry, QueueFault, Race, ReachTracker, Schedule, Step, check_invariants, person};

#[derive(Clone, Copy, Debug)]
pub(super) enum QueuedRace {
    PullBack,
    SendNow,
    DeleteAfterClaim,
    WithdrawWhileWaiting,
}

impl Schedule {
    pub(super) async fn queue_fault(&mut self, fault: QueueFault, reach: &ReachTracker) {
        if !self.model.queue.is_empty()
            || !self.holds.is_empty()
            || !self.model.revoked_senders.is_empty()
        {
            return;
        }
        let entries = Box::pin(fault.exercise(&self.rig, &self.session)).await;
        self.model.pause_all();
        if matches!(fault, QueueFault::PartialFeed { .. }) {
            self.model.delivered.extend(entries);
        } else {
            for request in entries {
                self.model.queued_history.push(request.clone());
                self.model.queue.push_back(ModelEntry {
                    request,
                    sender: person(1),
                    paused: true,
                });
            }
        }
        check_invariants(self).await;
        reach.hit(match fault {
            QueueFault::PartialFeed { known: true, .. } => Race::KnownNeighbour,
            QueueFault::PartialFeed { known: false, .. } => Race::UnknownNeighbour,
            QueueFault::CloseWhileOwed { .. } => Race::CloseWhileOwed,
            QueueFault::StopWhileOwed { .. } => Race::StopWhileOwed,
            QueueFault::StopWhileBehind { .. } => Race::StopWhileBehind,
        });
    }

    pub(super) async fn queue_then_change(&mut self, change: QueuedRace, reach: &ReachTracker) {
        let by_withdrawn = matches!(change, QueuedRace::WithdrawWhileWaiting);
        if by_withdrawn && self.model.revoked_senders.contains(&person(3)) {
            return;
        }
        if self.rig.agent.running().is_none() {
            self.run_checked(Step::TurnBeginsElsewhere, reach).await;
        }
        let target = self.rig.new_request_id();
        self.queue(
            target.clone(),
            by_withdrawn,
            self.rig.agent.running().is_some(),
        )
        .await;
        check_invariants(self).await;
        assert!(
            self.model.waits(&target),
            "the prompt must wait behind the running turn"
        );

        let kind = match change {
            QueuedRace::PullBack => QueueChangeKind::PullBack,
            QueuedRace::SendNow => QueueChangeKind::SendNow,
            QueuedRace::DeleteAfterClaim => {
                self.dispatch_through(&target, reach).await;
                assert!(self.model.dispatched_from_queue.contains(&target));
                QueueChangeKind::Delete
            }
            QueuedRace::WithdrawWhileWaiting => {
                self.run_checked(
                    Step::Withdraw {
                        only_when_waiting: true,
                        deny: true,
                    },
                    reach,
                )
                .await;
                assert!(self.model.never_deliverable.contains(&target));
                self.dispatch_through(&target, reach).await;
                return;
            }
        };
        self.change(kind, self.rig.new_request_id(), target, reach)
            .await;
        check_invariants(self).await;
    }

    async fn dispatch_through(&mut self, target: &RequestId, reach: &ReachTracker) {
        if self.model.any_paused() {
            self.run_checked(Step::Resume, reach).await;
        }
        for _ in 0..=self.model.queue.len() {
            if !self.model.waits(target) {
                return;
            }
            if self.model.blocked.contains(target) {
                assert_eq!(self.rig.agent.prompt_calls_for(target), 0);
                return;
            }
            if self.model.any_paused() && self.rig.agent.running().is_none() {
                if self.model.never_deliverable.contains(target) {
                    assert!(
                        self.model
                            .queue
                            .iter()
                            .any(|entry| entry.request == *target && entry.paused)
                    );
                    assert_eq!(self.rig.agent.prompt_calls_for(target), 0);
                    return;
                }
                self.change(
                    QueueChangeKind::SendNow,
                    self.rig.new_request_id(),
                    target.clone(),
                    reach,
                )
                .await;
                check_invariants(self).await;
            } else {
                self.run_checked(Step::EndTurn, reach).await;
            }
        }
        assert!(
            !self.model.waits(target),
            "turn ends did not drain the queue through {target}"
        );
    }
}

use super::{DrawnStep, Edit, HOLDS, Hold, HoldStep};
use crate::r67_r66_bodies_and_bytes::FaultKind;
use hegel::generators as gs;

#[derive(Clone, Copy, Debug)]
pub(super) enum Target {
    Fault(FaultKind),
    Held(Hold),
    Change(QueuedRace),
    StaleTurn,
    Interrupt,
    Fifo,
    Free,
}

pub(super) fn groups() -> impl Iterator<Item = (Target, u64)> {
    use QueuedRace::{DeleteAfterClaim, PullBack, SendNow, WithdrawWhileWaiting};
    FaultKind::ALL
        .into_iter()
        .map(Target::Fault)
        .chain(HOLDS.map(Target::Held))
        .chain([DeleteAfterClaim, PullBack, SendNow, WithdrawWhileWaiting].map(Target::Change))
        .chain([Target::StaleTurn, Target::Interrupt, Target::Fifo])
        .map(|target| (target, 5))
        .chain([(Target::Free, 40)])
}

// The first turn and the timing of competing inputs remain generated.
// Establish prerequisites before the random tail can revoke or archive.
pub(super) fn schedule(case: &hegel::TestCase, target: Target) -> Vec<DrawnStep> {
    use DrawnStep::{QueueThenChange, Single};
    let count = case.draw(gs::integers::<usize>().min_value(6).max_value(28));
    let queue = Step::Queue {
        by_withdrawn: false,
    };
    let opening = case.draw(gs::sampled_from(vec![
        Step::ExplicitStart,
        Step::Auto,
        Step::TurnBeginsElsewhere,
        queue,
    ]));
    let mut steps = vec![Single(opening)];
    if matches!(target, Target::Free) {
        let at = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
        steps.extend((1..at).map(|_| super::draw_step(case)));
        steps.push(DrawnStep::Fault(QueueFault::draw(case)));
    } else {
        for _ in 0..case.draw(gs::integers::<usize>().max_value(2)) {
            steps.push(Single(case.draw(gs::sampled_from(vec![
                Step::SteerRunning,
                Step::Auto,
                Step::OutOfOrder,
            ]))));
        }
    }
    match target {
        Target::Fault(kind) => steps.push(DrawnStep::Fault(kind.draw(case))),
        Target::Held(kind) => steps.push(DrawnStep::Hold(HoldStep {
            kind,
            seed: case.draw(gs::integers::<u8>()),
        })),
        Target::Change(change) => steps.push(QueueThenChange { change }),
        Target::StaleTurn => {
            steps.push(Single(Step::EndTurn));
            let mut checks = [Single(Step::SteerStale), Single(Step::InterruptStale)];
            if case.draw(gs::booleans()) {
                checks.reverse();
            }
            let at = case.draw(gs::integers::<usize>().max_value(2));
            steps.extend(checks);
            steps.insert(steps.len() - 2 + at, Single(Step::ExplicitStart));
        }
        Target::Interrupt | Target::Fifo => {
            let fifo = matches!(target, Target::Fifo);
            steps.push(Single(Step::SteerRunning));
            steps.push(Single(Step::OutOfOrder));
            for _ in 0..case.draw(
                gs::integers::<usize>()
                    .min_value(if fifo { 2 } else { 1 })
                    .max_value(3),
            ) {
                steps.push(Single(queue));
            }
            steps.push(Single(if fifo {
                Step::EndTurn
            } else {
                Step::InterruptRunning
            }));
        }
        Target::Free => {}
    }
    steps.extend((steps.len()..count).map(|_| super::draw_step(case)));
    steps
        .into_iter()
        .flat_map(|step| {
            let send = matches!(step,DrawnStep::Hold(hold) if hold.kind==Hold::Uncertain)
                .then_some(DrawnStep::Edit(Edit::Send));
            [step].into_iter().chain(send)
        })
        .collect()
}
