//! Hands each session its kept board notices at a local mark (notices/DEL-01, V1 Case 3).
//!
//! All of one session's waiting notices are claimed durably together before the writer runs,
//! offered as one notice, and their outcome committed after. A write left outstanding by a
//! restart is recorded as not known and never offered again. One session's failure is reported
//! and the pass goes on to the next session (O2).

use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    BoardNoticeHandoff, BoardNoticeHandoffRow, HandoffCommit, NoticeAttemptId,
};
use workspace_ids::SessionRef;

use super::{HandoverRunner, RecipientTurn, ReportFailure, group_by_recipient};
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
            .commit_board_notice_handoffs(target, &changes)
            .await?;
        Ok(())
    }

    /// Offers each session its waiting board notices once before the following mark.
    pub(super) async fn visit_board_notices(
        &mut self,
        following: SyncTime,
        report: ReportFailure<'_>,
    ) {
        let mut inbox = self.inbox.lock().await;
        let directory = inbox.recipient_directory();
        let rows = match inbox.board_notice_handoffs().await {
            Ok(rows) => rows,
            Err(error) => return report(error.into()),
        };
        drop(inbox);
        let waiting = rows
            .into_iter()
            .filter(|row| row.handoff == BoardNoticeHandoff::Waiting);
        for (target, rows) in group_by_recipient(waiting, |row| &row.target) {
            if self.stop.borrow().stopped || self.clock.now() >= following {
                return;
            }
            match self
                .visit_board_recipient(directory.as_ref(), &target, rows, following)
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
        rows: Vec<BoardNoticeHandoffRow>,
        following: SyncTime,
    ) -> Result<RecipientTurn, HandoverError> {
        let latest = self.clock.wall_deadline(following);
        let lookup = directory.query_until(&target.session_id, self.clock.as_ref(), latest);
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
            () = self.clock.sleep_until(latest) => return Ok(RecipientTurn::Continue),
            ready = self.port.ready(target) => ready,
        };
        let Ok(ready) = ready else {
            return Ok(RecipientTurn::Continue);
        };
        if self.clock.monotonic_now() >= latest || self.stop.borrow().stopped {
            return Ok(RecipientTurn::Continue);
        }
        let attempt = NoticeAttemptId::mint(self.clock.utc_now());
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
            latest,
            self.authority.clone(),
        )?;
        let outcome = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            outcome = async { ready.offer(notice).await } => outcome,
            () = self.clock.sleep_until(latest) => {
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
        self.inbox
            .lock()
            .await
            .commit_board_notice_handoffs(target, &settled)
            .await?;
        Ok(RecipientTurn::Continue)
    }
}
