//! Hands each sender session its write outcomes as one short entry at a mark (messages R13).
//!
//! Everything recorded since the last mark is taken at once, so a session gets at most one
//! entry a mark. An entry the session's writer wrote, or may have written, is gone: it is never
//! offered again. An entry that was never written (the session was not ready, its readiness
//! check ran out of time, the writer proved it did not write, or custody stopped first) goes
//! back to wait for the next mark, merged with whatever settled meanwhile.

use runtime_primitives::SyncTime;
use switchboard_machine_core_store::NoticeAttemptId;
use workspace_ids::SessionRef;

use super::{HandoverRunner, RecipientTurn, in_pass_order};
use crate::{
    custody_run_group::wait_for_stop,
    handover::NoticeWriteOutcome,
    handover_notice::ClaimedNotice,
    outcome_summary::{CheckedWait, DeliveryExplanation, WriteOutcomeSummary},
};

/// One mark's sender sessions with their outcomes, in this pass's order.
pub(super) type OutcomePass = Vec<(SessionRef, WriteOutcomeSummary)>;

/// What became of one session's offered entry.
enum OutcomeVisit {
    /// Written, or possibly written: never offered again.
    Consumed,
    /// Not written: waits for the next mark.
    NotWritten(WriteOutcomeSummary),
}

impl HandoverRunner {
    /// Takes every sender's waiting outcomes for this mark.
    pub(super) fn outcome_pass(&mut self) -> OutcomePass {
        let waiting = self.outcomes.lock().take_all();
        in_pass_order(waiting, &mut self.outcome_pass_start)
    }

    /// Returns outcomes this mark took but never offered.
    pub(super) fn requeue_outcomes(&self, pass: OutcomePass) {
        let mut digest = self.outcomes.lock();
        for (target, summary) in pass {
            digest.requeue(target, summary);
        }
    }

    /// Offers each sender session its entry once before `end`.
    pub(super) async fn run_outcome_pass(&mut self, pass: OutcomePass, end: SyncTime) {
        let count = pass.len();
        let mut sessions = pass.into_iter().enumerate();
        while let Some((visited, (target, summary))) = sessions.next() {
            if self.stop.borrow().stopped || self.clock.now() >= end {
                self.requeue_outcomes(
                    std::iter::once((target, summary))
                        .chain(sessions.map(|(_, rest)| rest))
                        .collect(),
                );
                return;
            }
            let (turn, visit) = self
                .visit_outcome_sender(&target, summary, end, count - visited)
                .await;
            if let OutcomeVisit::NotWritten(summary) = visit {
                self.outcomes.lock().requeue(target, summary);
            }
            if turn == RecipientTurn::Stopped {
                self.requeue_outcomes(sessions.map(|(_, rest)| rest).collect());
                return;
            }
        }
    }

    async fn visit_outcome_sender(
        &mut self,
        target: &SessionRef,
        mut summary: WriteOutcomeSummary,
        end: SyncTime,
        waiting: usize,
    ) -> (RecipientTurn, OutcomeVisit) {
        let latest = self.clock.wall_deadline(end);
        let visit_deadline = self.probe_deadline(end, latest, waiting);
        let ready = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => {
                return (RecipientTurn::Stopped, OutcomeVisit::NotWritten(summary));
            }
            () = self.clock.sleep_until(visit_deadline) => {
                return (RecipientTurn::Continue, OutcomeVisit::NotWritten(summary));
            }
            ready = self.port.ready(target) => ready,
        };
        let Ok(ready) = ready else {
            return (RecipientTurn::Continue, OutcomeVisit::NotWritten(summary));
        };
        if self.clock.monotonic_now() >= visit_deadline || self.stop.borrow().stopped {
            return (RecipientTurn::Continue, OutcomeVisit::NotWritten(summary));
        }
        if let Some(port) = &self.wait_port {
            let now = self.clock.monotonic_now();
            let lookup_deadline = now.after(visit_deadline.saturating_duration_since(now) / 2);
            let enrich = async {
                for pending in summary.pending_explanations() {
                    if self.clock.monotonic_now() >= lookup_deadline {
                        break;
                    }
                    let DeliveryExplanation::Pending(message) =
                        std::mem::replace(pending, DeliveryExplanation::Checked(None))
                    else {
                        continue;
                    };
                    let reply = port.detail(target, message, lookup_deadline).await.ok();
                    if let Some(detail) = reply.and_then(|reply| reply.detail)
                        && let Some(wait) = detail.wait
                    {
                        *pending = DeliveryExplanation::Checked(Some(CheckedWait {
                            reason: wait.reason,
                            cutoff: detail.cutoff,
                        }));
                    }
                }
            };
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => {
                    return (RecipientTurn::Stopped, OutcomeVisit::NotWritten(summary));
                }
                () = self.clock.sleep_until(lookup_deadline) => {}
                () = enrich => {}
            }
            // Do not spend another visit on explanations that missed this visit's budget.
            for pending in summary.pending_explanations() {
                *pending = DeliveryExplanation::Checked(None);
            }
        }
        // The writer consumes the claim, so a copy is kept for a proven non-write.
        let kept = summary.clone();
        let Ok(notice) = ClaimedNotice::outcomes(
            target.clone(),
            NoticeAttemptId::mint(self.clock.utc_now()),
            summary,
            visit_deadline,
            self.authority.clone(),
        ) else {
            return (RecipientTurn::Continue, OutcomeVisit::Consumed);
        };
        let outcome = tokio::select! {
            biased;
            // The writer may already have taken the entry; it is not offered again.
            () = wait_for_stop(&mut self.stop) => {
                return (RecipientTurn::Stopped, OutcomeVisit::Consumed);
            }
            outcome = async { ready.offer(notice).await } => Some(outcome),
            () = self.clock.sleep_until(visit_deadline) => None,
        };
        let visit = match outcome {
            Some(
                NoticeWriteOutcome::SteerNotInjected
                | NoticeWriteOutcome::SteerRefused
                | NoticeWriteOutcome::DefinitelyNotWritten(_),
            ) => OutcomeVisit::NotWritten(kept),
            Some(
                NoticeWriteOutcome::Written { .. }
                | NoticeWriteOutcome::SteerPendingPickup
                | NoticeWriteOutcome::NotKnown(_),
            )
            | None => OutcomeVisit::Consumed,
        };
        (RecipientTurn::Continue, visit)
    }
}

#[cfg(test)]
#[path = "outcome_handover_task_test.rs"]
mod tests;
