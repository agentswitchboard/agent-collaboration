//! Hands each session its kept board notices at a local mark (notices/DEL-01, V1 Case 3).
//!
//! All of one session's waiting notices are claimed durably together before the writer runs,
//! offered as one notice, and their outcome committed after. A write left outstanding by a
//! restart is recorded as not known and never offered again. One session's failure is reported
//! and the pass goes on to the next session (O2).
//!
//! The claim is all-or-nothing; settling the outcome is row by row, so a notice pruned past
//! retention while claimed never strands the rest of its session's notices in `Writing`.
//!
//! When the writer proves it never wrote the notice but returning the rows to waiting cannot
//! be committed, that return is kept and committed again at the next pass, so a notice the
//! session never saw is not silently lost while this process lives.

use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    BoardNoticeHandoff, BoardNoticeHandoffRow, BoardNoticeTargetRow, HandoffCommit, NoticeAttemptId,
};
use workspace_ids::SessionRef;

use super::{
    HandoverRunner, PassSessions, PassSlot, RecipientTurn, ReportFailure, UnsettledNonWrite,
    group_by_recipient, in_pass_order,
};
use crate::{
    board_notice_handover::{BoardNoticeEvent, board_notice_changes_for},
    custody_run_group::wait_for_stop,
    handover::{HandoverError, NoticeUncertainty, NoticeWriteOutcome},
    handover_notice::ClaimedNotice,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};

impl HandoverRunner {
    /// A board notice whose write was outstanding when custody stopped may have reached its
    /// session; it is recorded as not known.
    pub(super) async fn recover_board_notice_writing(&self, report: ReportFailure<'_>) {
        let rows = match self.inbox.lock().await.board_notice_handoffs().await {
            Ok(rows) => rows,
            Err(error) => return report(error.into()),
        };
        let writing = rows
            .into_iter()
            .filter(|row| matches!(row.handoff, BoardNoticeHandoff::Writing { .. }));
        for (target, rows) in group_by_recipient(writing, |row| &row.target) {
            if let Err(error) = self.recover_board_recipient(&target, &rows).await {
                report(error);
            }
        }
    }

    async fn recover_board_recipient(
        &self,
        target: &SessionRef,
        rows: &[BoardNoticeHandoffRow],
    ) -> Result<(), HandoverError> {
        let (changes, _) = board_notice_changes_for(rows, BoardNoticeEvent::RecoverWriting)?;
        self.inbox
            .lock()
            .await
            .settle_board_notice_handoffs(target, &changes)
            .await?;
        Ok(())
    }

    /// Commits again each known non-write whose return to waiting failed, so its notices wait
    /// for this pass. Each row settles on its own; a row finished another way or pruned since
    /// the claim needs no return. One still failing is reported and kept for the next pass.
    async fn settle_unsettled_non_writes(&mut self, report: ReportFailure<'_>) {
        for unsettled in std::mem::take(&mut self.unsettled_non_writes) {
            let settled = self
                .inbox
                .lock()
                .await
                .settle_board_notice_handoffs(&unsettled.target, &unsettled.changes)
                .await;
            if let Err(error) = settled {
                report(error.into());
                self.unsettled_non_writes.push(unsettled);
            }
        }
    }

    /// Offers each session its waiting board notices once before the following mark.
    #[cfg(test)]
    pub(super) async fn visit_board_notices(
        &mut self,
        following: SyncTime,
        report: ReportFailure<'_>,
    ) {
        let pass = self.board_pass(report).await;
        self.run_board_pass(pass, following, report).await;
    }

    /// Returns the known non-writes still owed, then the sessions with waiting board notices
    /// in this pass's order.
    pub(super) async fn board_pass(
        &mut self,
        report: ReportFailure<'_>,
    ) -> PassSessions<BoardNoticeTargetRow> {
        self.settle_unsettled_non_writes(report).await;
        let mut inbox = self.inbox.lock().await;
        let directory = inbox.recipient_directory();
        let waiting = match inbox.waiting_board_targets().await {
            Ok(rows) => rows,
            Err(error) => {
                report(error.into());
                Vec::new()
            }
        };
        drop(inbox);
        let sessions = in_pass_order(
            group_by_recipient(waiting, |row| &row.target),
            &mut self.board_pass_start,
        );
        PassSessions {
            directory,
            sessions,
        }
    }

    /// Offers each session in `pass` its waiting board notices once before `end`.
    pub(super) async fn run_board_pass(
        &mut self,
        pass: PassSessions<BoardNoticeTargetRow>,
        end: SyncTime,
        report: ReportFailure<'_>,
    ) {
        let PassSessions {
            directory,
            sessions,
        } = pass;
        let count = sessions.len();
        for (visited, (target, rows)) in sessions.into_iter().enumerate() {
            if self.stop.borrow().stopped || self.clock.now() >= end {
                return;
            }
            let pass = PassSlot {
                end,
                waiting: count - visited,
            };
            match self
                .visit_board_recipient(directory.as_ref(), &target, rows, pass)
                .await
            {
                Ok(RecipientTurn::Continue) => {}
                Ok(RecipientTurn::Stopped) => return,
                Err(error) => report(error),
            }
        }
    }

    async fn visit_board_recipient(
        &mut self,
        directory: &dyn RecipientSessionDirectory,
        target: &SessionRef,
        targets: Vec<BoardNoticeTargetRow>,
        pass: PassSlot,
    ) -> Result<RecipientTurn, HandoverError> {
        let latest = self.clock.wall_deadline(pass.end);
        let visit_deadline = self.probe_deadline(pass.end, latest, pass.waiting);
        let lookup_deadline = self.lookup_deadline(visit_deadline);
        let lookup = directory.query_until_or_known(
            &target.session_id,
            self.clock.as_ref(),
            lookup_deadline,
            visit_deadline,
        );
        let recipient = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            answer = lookup => answer,
        };
        if recipient != RecipientSessionAnswer::KnownOnce {
            return Ok(RecipientTurn::Continue);
        }
        // A session that is not open or cannot take input now keeps its notices waiting.
        let ready = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            () = self.clock.sleep_until(visit_deadline) => return Ok(RecipientTurn::Continue),
            ready = self.port.ready(target) => ready,
        };
        let Ok(ready) = ready else {
            return Ok(RecipientTurn::Continue);
        };
        if self.clock.monotonic_now() >= visit_deadline || self.stop.borrow().stopped {
            return Ok(RecipientTurn::Continue);
        }
        let arrivals: std::collections::BTreeMap<_, _> = targets
            .into_iter()
            .map(|row| (row.message_id, row.created_at_ms))
            .collect();
        let ids: Vec<_> = arrivals.keys().cloned().collect();
        let rows: Vec<_> = self
            .inbox
            .lock()
            .await
            .board_notices_by_id(&ids)
            .await?
            .into_iter()
            .filter(|row| row.handoff == BoardNoticeHandoff::Waiting && &row.target == target)
            .collect();
        if rows.is_empty()
            || self.clock.monotonic_now() >= visit_deadline
            || self.stop.borrow().stopped
        {
            return Ok(RecipientTurn::Continue);
        }
        // Readiness may have crossed the cutoff since the pass snapshot.
        let now = self.clock.utc_now();
        let cutoff = now
            .timestamp_millis()
            .saturating_sub(switchboard_machine_core_store::BOARD_NOTICE_EXPIRY_MILLIS);
        let (expired, rows): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| {
            arrivals
                .get(&row.message_id)
                .is_some_and(|at| *at <= cutoff)
        });
        if !expired.is_empty() {
            let (changes, _) = board_notice_changes_for(&expired, BoardNoticeEvent::Expire)?;
            self.inbox
                .lock()
                .await
                .settle_board_notice_handoffs(target, &changes)
                .await?;
        }
        if rows.is_empty() {
            return Ok(RecipientTurn::Continue);
        }
        let attempt = NoticeAttemptId::mint(now);
        let (claims, offer) = board_notice_changes_for(&rows, BoardNoticeEvent::Claim { attempt })?;
        if !offer
            || self
                .inbox
                .lock()
                .await
                .commit_board_notice_handoffs(target, &claims)
                .await?
                != HandoffCommit::Committed
        {
            return Ok(RecipientTurn::Continue);
        }
        let notice = ClaimedNotice::board(
            target.clone(),
            attempt,
            &rows,
            visit_deadline,
            self.authority.clone(),
        )?;
        let outcome = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            outcome = async { ready.offer(notice).await } => outcome,
            () = self.clock.sleep_until(visit_deadline) => {
                NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost)
            },
        };
        let claimed: Vec<_> = rows
            .into_iter()
            .zip(&claims)
            .map(|(row, claim)| BoardNoticeHandoffRow {
                handoff: claim.next,
                ..row
            })
            .collect();
        let (settled, _) = board_notice_changes_for(
            &claimed,
            BoardNoticeEvent::WriteFinished { attempt, outcome },
        )?;
        // Each claimed row settles on its own, so one pruned since the claim never strands
        // the rest in `Writing`.
        let committed = self
            .inbox
            .lock()
            .await
            .settle_board_notice_handoffs(target, &settled)
            .await;
        if let Err(error) = committed {
            // Only a proven non-write is returned later. A write that happened or may have
            // happened stays claimed, and a restart records it as not known.
            if settled
                .iter()
                .all(|change| change.next == BoardNoticeHandoff::Waiting)
            {
                self.unsettled_non_writes.push(UnsettledNonWrite {
                    target: target.clone(),
                    changes: settled,
                });
            }
            return Err(error.into());
        }
        Ok(RecipientTurn::Continue)
    }
}

#[cfg(test)]
#[path = "board_notice_handover_task_test.rs"]
mod tests;
