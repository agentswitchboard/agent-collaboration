//! Per-session single-flight coalesced staging and save queue (DEL-12, B1–B5, R47/R48, F1/F4/F5).
//!
//! Shared per `SessionRef` across owner replacements via [`HubSessionInbox`] so an old owner's
//! save or rollback never overlaps a replacement owner's rebase or staging (`F5`). At most one
//! SQLite save is ever in flight per session (`B1`), driven by an on-demand detached Tokio task
//! so cancelling a caller future after submission never aborts the save, rollback, or ordered hub
//! offer (`S1`, `F1`), while pre-submit cancellation atomically drops `PendingSaveWork` (`F4`).

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use switchboard_session_log::SessionLogSessionInput;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{
    DurablePublicationOutcome, OrderedTurn,
    publish_context::{FULL_INBOX_WAIT, PublishContext},
};
use crate::{
    RegistrationLookup, SessionLogWriter,
    owner_inbox::{
        HubPublicationBaseline, HubPublicationFact, HubPublicationStamp, HubSessionInbox,
        StagingRefused,
    },
    session_log_writer::PendingSaveWork,
};

#[path = "durable_publication_commit_run.rs"]
mod commit_run;

#[cfg(test)]
use commit_run::AfterPlanHook;
use commit_run::{CommitGate, CommitGateState, QueuedCommit, drive_commit_run};

/// Upper bound on how many consecutive normal commits coalesce into one SQLite save.
const MAX_COALESCED_COMMITS: usize = 64;

/// Inputs captured synchronously by `DurablePublisher::publish_commit` when enqueuing a commit.
pub(super) struct QueuedCommitInput {
    pub(super) stamp: HubPublicationStamp,
    pub(super) observed_at_seconds: i64,
    pub(super) facts: Vec<HubPublicationFact>,
    pub(super) reserved: Option<PendingSaveWork>,
    pub(super) turn: OrderedTurn,
    pub(super) context: PublishContext,
    pub(super) session: SessionLogSessionInput,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) registration: Arc<RegistrationLookup>,
}

struct QueuedRebase {
    seq: u64,
    incarnation: Uuid,
    inbox: HubSessionInbox,
    baseline: HubPublicationBaseline,
    writer: Arc<SessionLogWriter>,
    registration: Arc<RegistrationLookup>,
    reply: oneshot::Sender<Result<(), StagingRefused>>,
}

enum QueuedStage {
    Commit(Box<QueuedCommit>),
    Rebase(Box<QueuedRebase>),
}

impl QueuedStage {
    fn seq(&self) -> u64 {
        match self {
            Self::Commit(commit) => commit.seq,
            Self::Rebase(rebase) => rebase.seq,
        }
    }

    fn is_closed(&self) -> bool {
        match self {
            Self::Commit(commit) => commit.reply.is_closed(),
            Self::Rebase(rebase) => rebase.reply.is_closed(),
        }
    }
}

#[derive(Default)]
struct StageQueueState {
    active: bool,
    next_seq: u64,
    waiting: VecDeque<QueuedStage>,
}

/// Per-session FIFO single-flight queue driven by an on-demand detached Tokio task (`S1`, `F5`).
#[derive(Default)]
pub(super) struct StageQueue {
    state: Mutex<StageQueueState>,
    #[cfg(test)]
    after_plan_hook: AfterPlanHook,
}

/// Removes a still-waiting entry and atomically transitions any pre-submit `Pending(work)` gate
/// to `Cancelled` (dropping `PendingSaveWork` outside locks, `F4`/`R48`), while leaving
/// `Submitted` commits untouched so post-submit saves, rollbacks, and hub offers complete (`S1`/`F1`).
pub(super) struct StageTicket<T> {
    queue: Arc<StageQueue>,
    seq: u64,
    rx: oneshot::Receiver<T>,
    gate: Option<CommitGate>,
}

impl<T> Drop for StageTicket<T> {
    fn drop(&mut self) {
        self.rx.close();
        let removed = {
            let mut state = self.queue.lock_state();
            state
                .waiting
                .iter()
                .position(|entry| entry.seq() == self.seq)
                .and_then(|index| state.waiting.remove(index))
        };
        let pre_submit = self.gate.as_ref().and_then(|gate| {
            let mut state = gate.lock().unwrap_or_else(PoisonError::into_inner);
            match std::mem::replace(&mut *state, CommitGateState::Cancelled) {
                CommitGateState::Pending(work) => work,
                CommitGateState::Submitted => {
                    *state = CommitGateState::Submitted;
                    None
                }
                CommitGateState::Cancelled => None,
            }
        });
        // Drop outside locks so `PendingSaveWork::drop` never nests locks.
        drop(pre_submit);
        drop(removed);
    }
}

/// Releases `active` (and spawns a successor if work remains) if the detached driver panics.
struct ActiveDriverGuard {
    queue: Arc<StageQueue>,
    defused: bool,
}

impl ActiveDriverGuard {
    fn defuse(mut self) {
        self.defused = true;
    }
}

impl Drop for ActiveDriverGuard {
    fn drop(&mut self) {
        if self.defused {
            return;
        }
        let handle = tokio::runtime::Handle::try_current().ok();
        let respawn = {
            let mut state = self.queue.lock_state();
            if state.waiting.is_empty() || handle.is_none() {
                state.active = false;
                false
            } else {
                true
            }
        };
        if respawn && let Some(handle) = handle {
            handle.spawn(run_queue_until_empty(Arc::clone(&self.queue)));
        }
    }
}

impl StageQueue {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, StageQueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn arm_after_plan_pause(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self
            .after_plan_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(move || {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
        }));
        (entered_rx, release_tx)
    }

    fn enqueue<T>(
        self: &Arc<Self>,
        gate: Option<CommitGate>,
        build: impl FnOnce(u64, oneshot::Sender<T>) -> QueuedStage,
    ) -> StageTicket<T> {
        let (reply, rx) = oneshot::channel();
        let seq = {
            let mut state = self.lock_state();
            state.next_seq = state.next_seq.wrapping_add(1);
            let seq = state.next_seq;
            state.waiting.push_back(build(seq, reply));
            seq
        };
        StageTicket {
            queue: Arc::clone(self),
            seq,
            rx,
            gate,
        }
    }

    /// Enqueues a commit synchronously in owner order before returning its future.
    pub(super) fn enqueue_commit(
        self: &Arc<Self>,
        input: QueuedCommitInput,
    ) -> StageTicket<DurablePublicationOutcome> {
        let gate: CommitGate = Arc::new(Mutex::new(CommitGateState::Pending(input.reserved)));
        let queued_gate = Arc::clone(&gate);
        self.enqueue(Some(gate), |seq, reply| {
            QueuedStage::Commit(Box::new(QueuedCommit {
                seq,
                stamp: input.stamp,
                observed_at_seconds: input.observed_at_seconds,
                facts: input.facts,
                gate: queued_gate,
                turn: input.turn,
                context: input.context,
                session: input.session,
                writer: input.writer,
                registration: input.registration,
                reply,
            }))
        })
    }

    /// Enqueues a rebase boundary synchronously in owner order before returning its future.
    pub(super) fn enqueue_rebase(
        self: &Arc<Self>,
        incarnation: Uuid,
        inbox: HubSessionInbox,
        baseline: HubPublicationBaseline,
        writer: Arc<SessionLogWriter>,
        registration: Arc<RegistrationLookup>,
    ) -> StageTicket<Result<(), StagingRefused>> {
        self.enqueue(None, |seq, reply| {
            QueuedStage::Rebase(Box::new(QueuedRebase {
                seq,
                incarnation,
                inbox,
                baseline,
                writer,
                registration,
                reply,
            }))
        })
    }

    /// Ensures a detached driver is running for queued work and awaits `ticket`'s answer.
    pub(super) async fn drive_until_answered<T>(
        self: &Arc<Self>,
        mut ticket: StageTicket<T>,
    ) -> Option<T> {
        self.ensure_driver_started();
        (&mut ticket.rx).await.ok()
    }

    fn ensure_driver_started(self: &Arc<Self>) {
        let should_spawn = {
            let mut state = self.lock_state();
            if state.active || state.waiting.is_empty() {
                false
            } else {
                state.active = true;
                true
            }
        };
        if should_spawn {
            tokio::spawn(run_queue_until_empty(Arc::clone(self)));
        }
    }

    fn pop_next_turn_or_deactivate(&self) -> Option<DriverTurn> {
        let mut closed = Vec::new();
        let turn = {
            let mut state = self.lock_state();
            while state.waiting.front().is_some_and(QueuedStage::is_closed) {
                if let Some(entry) = state.waiting.pop_front() {
                    closed.push(entry);
                }
            }
            match state.waiting.pop_front() {
                None => {
                    state.active = false;
                    None
                }
                Some(QueuedStage::Rebase(rebase)) => Some(DriverTurn::Rebase(rebase)),
                Some(QueuedStage::Commit(first_commit)) => {
                    let incarnation = first_commit.stamp.incarnation;
                    let boundary = is_boundary_commit(&first_commit.facts);
                    let mut commits = vec![*first_commit];
                    if !boundary {
                        while commits.len() < MAX_COALESCED_COMMITS {
                            while state.waiting.front().is_some_and(QueuedStage::is_closed) {
                                if let Some(entry) = state.waiting.pop_front() {
                                    closed.push(entry);
                                }
                            }
                            if !matches!(
                                state.waiting.front(),
                                Some(QueuedStage::Commit(next))
                                    if next.stamp.incarnation == incarnation
                                        && !is_boundary_commit(&next.facts)
                            ) {
                                break;
                            }
                            if let Some(QueuedStage::Commit(next)) = state.waiting.pop_front() {
                                commits.push(*next);
                            }
                        }
                    }
                    Some(DriverTurn::Commits(commits))
                }
            }
        };
        // Drop closed entries outside `state` lock so `PendingSaveWork::drop` never nests locks.
        drop(closed);
        turn
    }

    fn push_front_commits(&self, commits: Vec<QueuedCommit>) {
        if commits.is_empty() {
            return;
        }
        let mut state = self.lock_state();
        for commit in commits.into_iter().rev() {
            state
                .waiting
                .push_front(QueuedStage::Commit(Box::new(commit)));
        }
    }
}

enum DriverTurn {
    Rebase(Box<QueuedRebase>),
    Commits(Vec<QueuedCommit>),
}

/// Allocator-reset commits run alone, never coalesced with neighbors.
fn is_boundary_commit(facts: &[HubPublicationFact]) -> bool {
    facts.iter().any(|fact| {
        matches!(
            fact,
            HubPublicationFact::ReplayBoundary | HubPublicationFact::HistoryUnavailable
        )
    })
}

async fn run_queue_until_empty(queue: Arc<StageQueue>) {
    let guard = ActiveDriverGuard {
        queue: Arc::clone(&queue),
        defused: false,
    };
    loop {
        let Some(turn) = queue.pop_next_turn_or_deactivate() else {
            guard.defuse();
            return;
        };
        match turn {
            DriverTurn::Rebase(rebase) => {
                // Fence superseded owner rebases before mutating `TypedItemView` (F5).
                let outcome = if !rebase.inbox.is_incarnation_current(rebase.incarnation) {
                    Err(StagingRefused)
                } else {
                    match rebase.registration.hub() {
                        Some(hub) => {
                            hub.stage_owner_rebase(
                                rebase.registration.session(),
                                rebase.incarnation,
                                &rebase.inbox,
                                &rebase.baseline,
                                &rebase.writer,
                                FULL_INBOX_WAIT,
                            )
                            .await
                        }
                        None => Ok(()),
                    }
                };
                let _ = rebase.reply.send(outcome);
            }
            DriverTurn::Commits(commits) => {
                drive_commit_run(
                    commits,
                    |rem| queue.push_front_commits(rem),
                    #[cfg(test)]
                    &queue.after_plan_hook,
                )
                .await;
            }
        }
    }
}
