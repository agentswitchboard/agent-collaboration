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
        let race = match fault {
            QueueFault::PartialFeed { known, .. } => {
                self.model.delivered.extend(entries);
                if known {
                    Race::KnownNeighbour
                } else {
                    Race::UnknownNeighbour
                }
            }
            _ => {
                for request in entries {
                    self.model.queued_history.push(request.clone());
                    self.model.queue.push_back(ModelEntry {
                        request,
                        sender: person(1),
                        paused: true,
                    });
                }
                if matches!(fault, QueueFault::CloseWhileOwed { .. }) {
                    Race::CloseWhileOwed
                } else {
                    Race::StopWhileOwed
                }
            }
        };
        check_invariants(self).await;
        reach.hit(race);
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
