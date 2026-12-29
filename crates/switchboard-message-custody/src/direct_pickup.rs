//! A taken steer can outlive the visit. Its attempt remains in custody while
//! other recipients use the rest of the mark.
use super::{
    ClaimedNotice, DirectHandoffRow, HandoffCommit, HandoffEvent, HandoverError, HandoverRunner,
    RecipientTurn, SessionRef, changes_for, wait_for_stop,
};
use crate::handover::{NoticeUncertainty, NoticeWriteOutcome as Outcome};
use crate::handover_notice::ManagedNoticeRun;
use switchboard_machine_core_store::DirectHandoffChange;
impl HandoverRunner {
    pub(super) async fn offer_direct(
        &mut self,
        target: &SessionRef,
        mut rows: Vec<DirectHandoffRow>,
        claims: Vec<DirectHandoffChange>,
        ready: Box<dyn ManagedNoticeRun>,
        notice: ClaimedNotice,
    ) -> Result<RecipientTurn, HandoverError> {
        let attempt = notice.attempt();
        let visit_deadline = notice.not_after();
        let signal = notice.pickup_signal();
        let mut offer = ready.offer(notice);
        let outcome = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            result = &mut offer => match result {
                Outcome::SteerPendingPickup => Outcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
                finished => finished,
            },
            () = signal.notified() => Outcome::SteerPendingPickup,
            () = self.clock.sleep_until(visit_deadline) =>
                Outcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
        };
        if matches!(
            outcome,
            crate::handover::NoticeWriteOutcome::DefinitelyNotWritten(
                crate::handover::NoticePreTakeRefusal::RunChanged
            )
        ) {
            self.waits.deferred(
                &rows,
                crate::handover_notice::NoticeDeferred::RunChanged,
                self.clock.utc_now(),
            );
        }
        for (row, claim) in rows.iter_mut().zip(claims) {
            row.handoff = claim.next;
        }
        let (settled, _) = changes_for(
            &rows,
            HandoffEvent::WriteFinished {
                attempt,
                outcome,
                now: self.clock.utc_now(),
            },
        )?;

        if self
            .inbox
            .lock()
            .await
            .commit_direct_handoffs(target, &settled)
            .await?
            == HandoffCommit::Committed
            && outcome == Outcome::SteerPendingPickup
        {
            for (row, change) in rows.iter_mut().zip(settled) {
                row.handoff = change.next;
            }
            let inbox = self.inbox.clone();
            let target = target.clone();
            let clock = self.clock.clone();
            let cutoff = rows
                .iter()
                .map(|row| row.expires_at)
                .min()
                .ok_or(HandoverError::Transition)?;
            self.pickups.spawn(async move {
                let deadline = clock.wall_deadline(runtime_primitives::SyncTime::from_unix_millis(
                    cutoff.timestamp_millis(),
                ));
                let result = tokio::select! {
                    biased;
                    () = clock.sleep_until(deadline) =>
                        Outcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
                    result = offer => result,
                };
                let completed_at = clock.utc_now();
                let event = match result {
                    Outcome::Written { .. } if completed_at < cutoff => {
                        HandoffEvent::PickupConfirmed {
                            attempt,
                            completed_at,
                        }
                    }
                    Outcome::Written { .. } => HandoffEvent::RecoverWriting,
                    Outcome::SteerNotInjected | Outcome::DefinitelyNotWritten(_) => {
                        HandoffEvent::PickupLost {
                            attempt,
                            reason: None,
                        }
                    }
                    Outcome::SteerRefused => HandoffEvent::WriteFinished {
                        attempt,
                        outcome: Outcome::SteerRefused,
                        now: clock.utc_now(),
                    },
                    Outcome::SteerPendingPickup | Outcome::NotKnown(_) => {
                        HandoffEvent::RecoverWriting
                    }
                };
                let (changes, _) = changes_for(&rows, event)?;
                inbox
                    .lock()
                    .await
                    .commit_direct_handoffs(&target, &changes)
                    .await?;
                Ok(())
            });
        }
        Ok(RecipientTurn::Continue)
    }
}
