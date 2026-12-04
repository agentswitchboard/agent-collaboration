//! Runs the local handover minute and commits decisions around the managed writer.
//!
//! Each session's handover is its own unit of work (notices O2): a failure for one session is
//! reported and the runner goes on to the next session in the same pass, so one bad row or
//! writer never stalls the notices owed to every other session. A session's lookup and
//! readiness check get a fair share of what is left of its pass, not all of it, and each pass
//! starts one session further on than the last, so a session that stalls never keeps the
//! others waiting mark after mark.
//!
//! A mark runs two passes, direct messages and board notices, each with its own budget: while
//! both have sessions waiting, the pass that goes first must finish halfway to the following
//! mark and the other has the rest, and which goes first flips every mark. A stalled lookup,
//! readiness check or writer in one pass so delays the other by at most one mark.

use std::{collections::BTreeMap, sync::Arc};

use router_clock::{ClockInstant, RuntimeClock};
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    BoardNoticeHandoffChange, DirectHandoff, DirectHandoffRow, HandoffCommit, NoticeAttemptId,
};
use tokio::sync::watch;
use workspace_ids::SessionRef;
use workspace_model::central_mail::MessageDelivery;

use crate::{
    custody_run_group::{CustodyRunState, wait_for_stop},
    flush_marks::next_mark_after,
    handover::{HandoffEvent, HandoverError, changes_for},
    handover_notice::{ClaimedNotice, ManagedNoticePort, NoticeAuthority},
    offer_taker::SharedRecipientInbox,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};

pub(super) struct HandoverRunner {
    port: Arc<dyn ManagedNoticePort>,
    inbox: SharedRecipientInbox,
    clock: Arc<dyn RuntimeClock>,
    authority: Arc<NoticeAuthority>,
    stop: watch::Receiver<CustodyRunState>,
    /// The first mark after custody started, fixed before the runner's task is scheduled.
    first_mark: SyncTime,
    /// The session each kind of pass started with last time; the next pass starts after it.
    direct_pass_start: Option<SessionRef>,
    board_pass_start: Option<SessionRef>,
    /// Whether the board-notice pass goes first at the next mark; it flips every mark.
    board_pass_first: bool,
    /// Board notices the writer proved it never wrote, whose return to waiting could not be
    /// committed. They are committed again at the next pass while this process lives; after a
    /// restart, recovery records the still-claimed rows as not known, so none is offered twice.
    unsettled_non_writes: Vec<UnsettledNonWrite>,
}

/// One session's known non-write: the changes that return its claimed board notices from
/// `Writing { attempt }` to `Waiting`. Each change's `expected` step names the attempt.
struct UnsettledNonWrite {
    target: SessionRef,
    changes: Vec<BoardNoticeHandoffChange>,
}

/// Where the pass stands after one session's handover.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecipientTurn {
    /// Go on to the next session.
    Continue,
    /// Custody is stopping; the pass ends here.
    Stopped,
}

/// The runner's sink for one session's failure; the pass goes on after it.
type ReportFailure<'report> = &'report mut (dyn FnMut(HandoverError) + Send);

impl HandoverRunner {
    pub(super) fn new(
        port: Arc<dyn ManagedNoticePort>,
        inbox: SharedRecipientInbox,
        clock: Arc<dyn RuntimeClock>,
        authority: Arc<NoticeAuthority>,
        stop: watch::Receiver<CustodyRunState>,
    ) -> Self {
        let first_mark = next_mark_after(clock.now());
        Self {
            port,
            inbox,
            clock,
            authority,
            stop,
            first_mark,
            direct_pass_start: None,
            board_pass_start: None,
            board_pass_first: false,
            unsettled_non_writes: Vec::new(),
        }
    }

    /// How long one session's lookup, readiness check, or offer may take: an equal share of what
    /// is left before the pass's `end` among the `waiting` sessions not yet visited, and never
    /// past the session's own `latest`.
    fn probe_deadline(&self, end: SyncTime, latest: ClockInstant, waiting: usize) -> ClockInstant {
        share_deadline(
            self.clock.monotonic_now(),
            self.clock.wall_deadline(end),
            latest,
            waiting,
        )
    }

    pub(super) async fn run(mut self, mut report: impl FnMut(HandoverError) + Send) {
        let mut mark = self.first_mark;
        self.recover_writing(&mut report).await;
        self.recover_board_notice_writing(&mut report).await;
        loop {
            let wake = self.clock.wall_deadline(mark);
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => return,
                () = self.clock.sleep_until(wake) => {}
            }
            let now = self.clock.now();
            if now < mark {
                continue;
            }
            let next = next_mark_after(now);
            let following = next_mark_after(mark);
            // A delayed poll must not catch up an old minute's notice.
            if now < following {
                self.visit_mark(following, &mut report).await;
            }
            mark = next;
        }
    }

    /// Every direct write outstanding when custody stopped may have reached its session.
    async fn recover_writing(&self, report: ReportFailure<'_>) {
        let rows = match self.inbox.lock().await.direct_handoffs().await {
            Ok(rows) => rows,
            Err(error) => return report(error.into()),
        };
        let writing = rows
            .into_iter()
            .filter(|row| matches!(row.handoff, DirectHandoff::Writing { .. }));
        for (target, rows) in group_by_recipient(writing, |row| &row.target) {
            if let Err(error) = self.recover_recipient(&target, &rows).await {
                report(error);
            }
        }
    }

    async fn recover_recipient(
        &self,
        target: &SessionRef,
        rows: &[DirectHandoffRow],
    ) -> Result<(), HandoverError> {
        let (changes, _) = changes_for(rows, HandoffEvent::RecoverWriting)?;
        self.inbox
            .lock()
            .await
            .commit_direct_handoffs(target, &changes)
            .await?;
        Ok(())
    }

    /// Runs the mark's direct and board-notice passes before `following`, each with its own
    /// budget, the first pass flipping every mark.
    async fn visit_mark(&mut self, following: SyncTime, report: ReportFailure<'_>) {
        let direct = self.direct_pass(report).await;
        let board = self.board_pass(report).await;
        let first_end = if direct.sessions.is_empty() || board.sessions.is_empty() {
            following
        } else {
            halfway(self.clock.now(), following)
        };
        let board_first = self.board_pass_first;
        self.board_pass_first = !board_first;
        if board_first {
            self.run_board_pass(board, first_end, report).await;
            self.run_direct_pass(direct, following, report).await;
        } else {
            self.run_direct_pass(direct, first_end, report).await;
            self.run_board_pass(board, following, report).await;
        }
    }

    /// The sessions with waiting automatic direct messages, in this pass's order.
    async fn direct_pass(&mut self, report: ReportFailure<'_>) -> PassSessions<DirectHandoffRow> {
        let mut inbox = self.inbox.lock().await;
        let directory = inbox.recipient_directory();
        let rows = match inbox.waiting_notice_handoffs().await {
            Ok(rows) => rows,
            Err(error) => {
                report(error.into());
                Vec::new()
            }
        };
        drop(inbox);
        let waiting = rows.into_iter().filter(|row| {
            row.delivery == MessageDelivery::Auto && row.handoff == DirectHandoff::Waiting
        });
        let sessions = in_pass_order(
            group_by_recipient(waiting, |row| &row.target),
            &mut self.direct_pass_start,
        );
        PassSessions {
            directory,
            sessions,
        }
    }

    /// Offers each session its waiting automatic direct messages once before `end`.
    async fn run_direct_pass(
        &mut self,
        pass: PassSessions<DirectHandoffRow>,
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
                .visit_recipient(directory.as_ref(), &target, rows, pass)
                .await
            {
                Ok(RecipientTurn::Continue) => {}
                Ok(RecipientTurn::Stopped) => return,
                Err(error) => report(error),
            }
        }
    }

    async fn visit_recipient(
        &mut self,
        directory: &dyn RecipientSessionDirectory,
        target: &SessionRef,
        rows: Vec<DirectHandoffRow>,
        pass: PassSlot,
    ) -> Result<RecipientTurn, HandoverError> {
        let end = pass.end;
        let now = self.clock.utc_now();
        let (expired, mut rows): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|row| row.expires_at <= now);
        if !expired.is_empty() {
            let (changes, _) = changes_for(&expired, HandoffEvent::Cutoff { now })?;
            self.inbox
                .lock()
                .await
                .commit_direct_handoffs(target, &changes)
                .await?;
        }
        let Some(expiry) = rows.iter().map(|row| row.expires_at).min() else {
            return Ok(RecipientTurn::Continue);
        };
        let latest = self.clock.wall_deadline(SyncTime::from_unix_millis(
            expiry.timestamp_millis().min(end.unix_millis()),
        ));
        let visit_deadline = self.probe_deadline(end, latest, pass.waiting);
        let lookup = directory.query_until(&target.session_id, self.clock.as_ref(), visit_deadline);
        let recipient = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            answer = lookup => answer,
        };
        if recipient != RecipientSessionAnswer::KnownOnce {
            return Ok(RecipientTurn::Continue);
        }
        let ready = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            () = self.clock.sleep_until(visit_deadline) => return Ok(RecipientTurn::Continue),
            ready = self.port.ready(target) => ready,
        };
        let Ok(ready) = ready else {
            return Ok(RecipientTurn::Continue);
        };
        let now = self.clock.utc_now();
        if self.clock.monotonic_now() >= visit_deadline || self.stop.borrow().stopped {
            return Ok(RecipientTurn::Continue);
        }
        let attempt = NoticeAttemptId::mint(now);
        let (claims, offer) = changes_for(&rows, HandoffEvent::EligibleAtMark { attempt, now })?;
        if !offer
            || self
                .inbox
                .lock()
                .await
                .commit_direct_handoffs(target, &claims)
                .await?
                != HandoffCommit::Committed
        {
            return Ok(RecipientTurn::Continue);
        }
        let notice = ClaimedNotice::new(
            target.clone(),
            attempt,
            claims.iter().map(|row| row.message_id.clone()).collect(),
            visit_deadline,
            expiry,
            self.authority.clone(),
        )?;
        let outcome = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            outcome = async { ready.offer(notice).await } => outcome,
            () = self.clock.sleep_until(visit_deadline) => {
                crate::handover::NoticeWriteOutcome::NotKnown(
                    crate::handover::NoticeUncertainty::WriterOutcomeLost,
                )
            },
        };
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
        self.inbox
            .lock()
            .await
            .commit_direct_handoffs(target, &settled)
            .await?;
        Ok(RecipientTurn::Continue)
    }
}

#[path = "board_notice_handover_task.rs"]
mod board_notice_handover_task;
#[cfg(test)]
#[path = "handover_task_oracle_test.rs"]
mod oracle_tests;

/// Where one session's visit sits in its pass: when the pass must finish (the following mark,
/// or halfway to it when it goes first and the other pass has sessions waiting), and how many
/// sessions, this one included, are still to be visited.
#[derive(Clone, Copy, Debug)]
struct PassSlot {
    end: SyncTime,
    waiting: usize,
}

/// One pass's sessions in visiting order, with the session lookup they share.
struct PassSessions<Row> {
    directory: Arc<dyn RecipientSessionDirectory>,
    sessions: Vec<(SessionRef, Vec<Row>)>,
}

/// Equal share of the remaining pass budget `[now, end]` across `waiting` sessions, clamped by
/// `latest`.
fn share_deadline(
    now: ClockInstant,
    end: ClockInstant,
    latest: ClockInstant,
    waiting: usize,
) -> ClockInstant {
    let left = end.saturating_duration_since(now);
    let share = left / u32::try_from(waiting.max(1)).unwrap_or(u32::MAX);
    now.after(share).min(latest)
}

/// The time halfway from `now` to `following`, where a mark's first pass ends while the
/// second has sessions waiting.
fn halfway(now: SyncTime, following: SyncTime) -> SyncTime {
    let (now, following) = (now.unix_millis(), following.unix_millis());
    SyncTime::from_unix_millis(now.saturating_add(following.saturating_sub(now) / 2))
}

/// The pass's sessions, starting with the first one after the session the previous pass
/// started with and wrapping round, so the front of the line moves on every pass. Records
/// this pass's first session for the next.
fn in_pass_order<Row>(
    mut sessions: BTreeMap<SessionRef, Vec<Row>>,
    previous_start: &mut Option<SessionRef>,
) -> Vec<(SessionRef, Vec<Row>)> {
    let mut ordered = Vec::with_capacity(sessions.len());
    let mut last = None;
    if let Some(start) = previous_start.as_ref() {
        let mut from_start = sessions.split_off(start);
        last = from_start.remove_entry(start);
        ordered.extend(from_start);
    }
    ordered.extend(sessions);
    ordered.extend(last);
    if let Some((first, _)) = ordered.first() {
        *previous_start = Some(first.clone());
    }
    ordered
}

/// One session's rows together, sessions in a stable order.
fn group_by_recipient<Row>(
    rows: impl IntoIterator<Item = Row>,
    target: impl Fn(&Row) -> &SessionRef,
) -> BTreeMap<SessionRef, Vec<Row>> {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in rows {
        groups.entry(target(&row).clone()).or_default().push(row);
    }
    groups
}
