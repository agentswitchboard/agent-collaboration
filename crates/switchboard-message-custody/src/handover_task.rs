//! Runs the local handover minute and commits decisions around the managed writer.
//!
//! Each session's handover is its own unit of work (notices O2): a failure for one session is
//! reported and the runner goes on to the next session in the same pass, so one bad row or
//! writer never stalls the notices owed to every other session. A session's lookup and
//! readiness check get a fair share of what is left of its pass, not all of it, and each pass
//! starts one session further on than the last, so a session that stalls never keeps the
//! others waiting mark after mark.
//!
//! A mark runs three passes, direct messages, board notices and the senders' write outcomes
//! (R13), each with its own budget: each pass with sessions waiting gets an equal share of what
//! is left of the mark when it starts, and the pass that goes first moves on every mark, to the
//! pass after the one that went first last time. A stalled lookup, readiness check or writer in
//! one pass so delays the others by at most a mark or two.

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
    outcome_digest::SharedOutcomeDigest,
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};

pub(super) struct HandoverRunner {
    wait_port: Option<Arc<dyn crate::message_waits::MessageWaitPort>>,
    waits: crate::message_waits::MessageWaits,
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
    outcome_pass_start: Option<SessionRef>,
    /// The pass the next mark tries first; the mark after starts one past whichever went first.
    next_first_pass: MarkPass,
    /// Senders' settled write outcomes waiting for their minute mark (R13).
    outcomes: SharedOutcomeDigest,
    /// Board notices the writer proved it never wrote, whose return to waiting could not be
    /// committed. They are committed again at the next pass while this process lives; after a
    /// restart, recovery records the still-claimed rows as not known, so none is offered twice.
    unsettled_non_writes: Vec<UnsettledNonWrite>,
    #[cfg(feature = "test-support")]
    waiting_for_mark: Option<watch::Sender<Option<SyncTime>>>,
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
        outcomes: SharedOutcomeDigest,
    ) -> Self {
        let first_mark = next_mark_after(clock.now());
        Self {
            wait_port: None,
            waits: crate::message_waits::MessageWaits::default(),
            port,
            inbox,
            clock,
            authority,
            stop,
            first_mark,
            direct_pass_start: None,
            board_pass_start: None,
            outcome_pass_start: None,
            next_first_pass: MarkPass::Direct,
            outcomes,
            unsettled_non_writes: Vec::new(),
            #[cfg(feature = "test-support")]
            waiting_for_mark: None,
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn with_mark_observer(
        mut self,
        waiting_for_mark: Option<watch::Sender<Option<SyncTime>>>,
    ) -> Self {
        self.waiting_for_mark = waiting_for_mark;
        self
    }

    pub(super) fn with_message_waits(
        mut self,
        port: Option<Arc<dyn crate::message_waits::MessageWaitPort>>,
    ) -> Self {
        self.wait_port = port;
        self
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

    /// Half of what this visit has left for recipient lookup, leaving the other half for
    /// readiness and delivery.
    fn lookup_deadline(&self, visit_deadline: ClockInstant) -> ClockInstant {
        lookup_share_deadline(self.clock.monotonic_now(), visit_deadline)
    }

    pub(super) async fn run(mut self, mut report: impl FnMut(HandoverError) + Send) {
        let mut mark = self.first_mark;
        self.recover_writing(&mut report).await;
        self.recover_board_notice_writing(&mut report).await;
        loop {
            let wake = self.clock.wall_deadline(mark);
            #[cfg(feature = "test-support")]
            if let Some(waiting_for_mark) = &self.waiting_for_mark {
                waiting_for_mark.send_replace(Some(mark));
            }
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
        let rows = match self.inbox.lock().await.writing_direct_handoffs().await {
            Ok(rows) => rows,
            Err(error) => return report(error.into()),
        };
        for (target, rows) in group_by_recipient(rows, |row| &row.target) {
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

    /// Runs the mark's direct, board-notice and write-outcome passes before `following`. Each
    /// pass with sessions waiting ends at its equal share of what is left of the mark, in an
    /// order that starts one past the pass that went first at the last mark.
    async fn visit_mark(&mut self, following: SyncTime, report: ReportFailure<'_>) {
        let mut direct = Some(self.direct_pass(report).await);
        let mut board = Some(self.board_pass(report).await);
        let mut outcomes = Some(self.outcome_pass());
        let waiting = |pass: MarkPass| match pass {
            MarkPass::Direct => direct
                .as_ref()
                .is_some_and(|pass| !pass.sessions.is_empty()),
            MarkPass::Board => board.as_ref().is_some_and(|pass| !pass.sessions.is_empty()),
            MarkPass::Outcomes => outcomes.as_ref().is_some_and(|pass| !pass.is_empty()),
        };
        let busy;
        (busy, self.next_first_pass) = mark_order(self.next_first_pass, waiting);
        for (position, pass) in busy.iter().enumerate() {
            let end = share_of_mark(self.clock.now(), following, busy.len() - position);
            match pass {
                MarkPass::Direct => {
                    if let Some(direct) = direct.take() {
                        self.run_direct_pass(direct, end, report).await;
                    }
                }
                MarkPass::Board => {
                    if let Some(board) = board.take() {
                        self.run_board_pass(board, end, report).await;
                    }
                }
                MarkPass::Outcomes => {
                    if let Some(outcomes) = outcomes.take() {
                        self.run_outcome_pass(outcomes, end).await;
                    }
                }
            }
        }
        // A pass with nothing waiting runs nothing; outcomes taken but never offered wait for
        // the next mark.
        if let Some(outcomes) = outcomes {
            self.requeue_outcomes(outcomes);
        }
        // Advisory traffic uses only time left after all delivery passes.
        if let Some(port) = &self.wait_port {
            let deadline = self.clock.wall_deadline(following);
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => {}
                () = self.clock.sleep_until(deadline) => {}
                () = self.waits.flush(port.as_ref(), deadline) => {}
            }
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
        self.waits.start_mark(&rows);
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
        // A crash may have separated the committed mirror from its inbox drain.
        if recipient == RecipientSessionAnswer::SessionClosed {
            let (changes, _) = changes_for(&rows, HandoffEvent::SessionClosed)?;
            self.inbox
                .lock()
                .await
                .commit_direct_handoffs(target, &changes)
                .await?;
            return Ok(RecipientTurn::Continue);
        }
        if recipient != RecipientSessionAnswer::KnownOnce {
            return Ok(RecipientTurn::Continue);
        }
        let ready = tokio::select! {
            biased;
            () = wait_for_stop(&mut self.stop) => return Ok(RecipientTurn::Stopped),
            () = self.clock.sleep_until(visit_deadline) => return Ok(RecipientTurn::Continue),
            ready = self.port.ready(target) => ready,
        };
        let ready = match ready {
            Ok(run) => run,
            Err(deferred) => {
                use crate::handover_notice::NoticeDeferred;
                if self.stop.borrow().stopped || self.clock.monotonic_now() >= visit_deadline {
                    return Ok(RecipientTurn::Continue);
                }
                self.waits.deferred(&rows, deferred, self.clock.utc_now());
                if matches!(deferred, NoticeDeferred::NotOpen | NoticeDeferred::NoWayIn)
                    && let Some(port) = self.port.fallback_nudge()
                {
                    use crate::fallback_nudge::{WaitingFallbackBatch, WaitingFallbackPayload};
                    port.enqueue_waiting(WaitingFallbackBatch {
                        target: target.clone(),
                        payload: WaitingFallbackPayload::Direct {
                            message_ids: rows.into_iter().map(|row| row.message_id).collect(),
                        },
                    });
                }
                return Ok(RecipientTurn::Continue);
            }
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
#[path = "outcome_handover_task.rs"]
mod outcome_handover_task;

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

/// Half of the remaining visit budget `[now, visit_deadline]` for recipient lookup, leaving the
/// other half for readiness and delivery.
fn lookup_share_deadline(now: ClockInstant, visit_deadline: ClockInstant) -> ClockInstant {
    let left = visit_deadline.saturating_duration_since(now);
    now.after(left / 2)
}

/// One of a mark's three passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MarkPass {
    Direct,
    Board,
    Outcomes,
}

impl MarkPass {
    /// The pass after this one, wrapping round.
    fn following(self) -> Self {
        match self {
            Self::Direct => Self::Board,
            Self::Board => Self::Outcomes,
            Self::Outcomes => Self::Direct,
        }
    }

    /// All three passes, starting with this one.
    fn rotation(self) -> [Self; 3] {
        let second = self.following();
        [self, second, second.following()]
    }
}

/// The passes with sessions waiting, in this mark's order starting at `first`, and the pass
/// the next mark tries first: the one after the pass that goes first now. A mark with nothing
/// waiting leaves the turn where it was.
fn mark_order(first: MarkPass, waiting: impl Fn(MarkPass) -> bool) -> (Vec<MarkPass>, MarkPass) {
    let busy: Vec<MarkPass> = first
        .rotation()
        .into_iter()
        .filter(|pass| waiting(*pass))
        .collect();
    let next = busy
        .first()
        .map_or(first, |going_first| going_first.following());
    (busy, next)
}

/// Where a pass that starts at `now` must end when it and `passes_left - 1` later passes share
/// what is left of the mark before `following` equally.
fn share_of_mark(now: SyncTime, following: SyncTime, passes_left: usize) -> SyncTime {
    let (now, following) = (now.unix_millis(), following.unix_millis());
    let passes = i64::try_from(passes_left.max(1)).unwrap_or(i64::MAX);
    SyncTime::from_unix_millis(now.saturating_add(following.saturating_sub(now) / passes))
}

/// The time halfway from `now` to `following`, where the first of two busy passes ends.
#[cfg(test)]
fn halfway(now: SyncTime, following: SyncTime) -> SyncTime {
    share_of_mark(now, following, 2)
}

/// The pass's sessions, starting with the first one after the session the previous pass
/// started with and wrapping round, so the front of the line moves on every pass. Records
/// this pass's first session for the next.
fn in_pass_order<Value>(
    mut sessions: BTreeMap<SessionRef, Value>,
    previous_start: &mut Option<SessionRef>,
) -> Vec<(SessionRef, Value)> {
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

#[cfg(test)]
#[path = "fallback_nudge_test.rs"]
mod fallback_tests;
