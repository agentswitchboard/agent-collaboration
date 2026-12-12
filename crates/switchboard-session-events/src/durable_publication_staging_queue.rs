//! Single-flight coalesced staging and save queue for one session owner (DEL-12, B1–B5, R47/R48).
//!
//! At most one SQLite save is ever in flight per session (`B1`), driven by a detached Tokio task
//! spawned on demand so cancelling a caller future never aborts an in-flight save, rollback, or
//! surviving coalesced sibling (`S1`). Back-to-back normal commits coalesce into one combined
//! `WriterRequest::Events` commit (`Rebase`, `ReplayBoundary`, and `HistoryUnavailable` run
//! alone).

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::oneshot;

use super::publish_context::FULL_INBOX_WAIT;
use crate::{
    owner_inbox::{HubPublicationBaseline, HubPublicationFact, HubSessionInbox, StagingRefused},
    session_log_writer::PendingSaveWork,
};

#[path = "durable_publication_commit_run.rs"]
mod commit_run;

use commit_run::{QueuedCommit, SharedReservation, drive_commit_run};
pub(super) use commit_run::{StageDriverContext, StagedCommitOutcome};

/// Upper bound on how many consecutive normal commits coalesce into one SQLite save.
const MAX_COALESCED_COMMITS: usize = 64;

struct QueuedRebase {
    seq: u64,
    inbox: HubSessionInbox,
    baseline: HubPublicationBaseline,
    reply: oneshot::Sender<Result<(), StagingRefused>>,
}

enum QueuedStage {
    Commit(QueuedCommit),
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

/// Per-session FIFO single-flight queue driven by an on-demand detached Tokio task (`S1`).
#[derive(Default)]
pub(super) struct StageQueue {
    state: Mutex<StageQueueState>,
}

/// Removes a still-waiting entry and synchronously drops any pre-submit `PendingSaveWork` if
/// the caller's future is dropped before `submit_save` (R48), while leaving post-submit saves
/// and rollbacks intact (`S1`).
pub(super) struct StageTicket<T> {
    queue: Arc<StageQueue>,
    seq: u64,
    rx: oneshot::Receiver<T>,
    reserved: Option<SharedReservation>,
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
        let pre_submit = self
            .reserved
            .as_ref()
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take());
        // Drop outside locks so `PendingSaveWork::drop` never nests locks.
        drop(pre_submit);
        drop(removed);
    }
}

/// Releases `active` (and spawns a successor if work remains) if the detached driver panics.
struct ActiveDriverGuard {
    queue: Arc<StageQueue>,
    ctx: StageDriverContext,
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
            handle.spawn(run_queue_until_empty(
                Arc::clone(&self.queue),
                self.ctx.clone(),
            ));
        }
    }
}

impl StageQueue {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, StageQueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enqueue<T>(
        self: &Arc<Self>,
        reserved: Option<SharedReservation>,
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
            reserved,
        }
    }

    /// Enqueues a commit synchronously in owner order before returning its future.
    pub(super) fn enqueue_commit(
        self: &Arc<Self>,
        facts: Vec<HubPublicationFact>,
        reserved: Option<PendingSaveWork>,
    ) -> StageTicket<StagedCommitOutcome> {
        let shared = reserved.map(|work| Arc::new(Mutex::new(Some(work))));
        let queued_reserved = shared.clone();
        self.enqueue(shared, |seq, reply| {
            QueuedStage::Commit(QueuedCommit {
                seq,
                facts,
                reserved: queued_reserved,
                reply,
            })
        })
    }

    /// Enqueues a rebase boundary synchronously in owner order before returning its future.
    pub(super) fn enqueue_rebase(
        self: &Arc<Self>,
        inbox: HubSessionInbox,
        baseline: HubPublicationBaseline,
    ) -> StageTicket<Result<(), StagingRefused>> {
        self.enqueue(None, |seq, reply| {
            QueuedStage::Rebase(Box::new(QueuedRebase {
                seq,
                inbox,
                baseline,
                reply,
            }))
        })
    }

    /// Ensures a detached driver is running for queued work and awaits `ticket`'s answer.
    pub(super) async fn drive_until_answered<T>(
        self: &Arc<Self>,
        mut ticket: StageTicket<T>,
        ctx: StageDriverContext,
    ) -> Option<T> {
        self.ensure_driver_started(ctx);
        (&mut ticket.rx).await.ok()
    }

    fn ensure_driver_started(self: &Arc<Self>, ctx: StageDriverContext) {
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
            tokio::spawn(run_queue_until_empty(Arc::clone(self), ctx));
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
                    let boundary = is_boundary_commit(&first_commit.facts);
                    let mut commits = vec![first_commit];
                    if !boundary {
                        while commits.len() < MAX_COALESCED_COMMITS {
                            while state.waiting.front().is_some_and(QueuedStage::is_closed) {
                                if let Some(entry) = state.waiting.pop_front() {
                                    closed.push(entry);
                                }
                            }
                            if !matches!(
                                state.waiting.front(),
                                Some(QueuedStage::Commit(next)) if !is_boundary_commit(&next.facts)
                            ) {
                                break;
                            }
                            if let Some(QueuedStage::Commit(next)) = state.waiting.pop_front() {
                                commits.push(next);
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
            state.waiting.push_front(QueuedStage::Commit(commit));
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

async fn run_queue_until_empty(queue: Arc<StageQueue>, ctx: StageDriverContext) {
    let guard = ActiveDriverGuard {
        queue: Arc::clone(&queue),
        ctx: ctx.clone(),
        defused: false,
    };
    loop {
        let Some(turn) = queue.pop_next_turn_or_deactivate() else {
            guard.defuse();
            return;
        };
        match turn {
            DriverTurn::Rebase(rebase) => {
                let outcome = match ctx.registration.hub() {
                    Some(hub) => {
                        hub.stage_owner_rebase(
                            ctx.registration.session(),
                            &rebase.inbox,
                            &rebase.baseline,
                            &ctx.writer,
                            FULL_INBOX_WAIT,
                        )
                        .await
                    }
                    None => Ok(()),
                };
                let _ = rebase.reply.send(outcome);
            }
            DriverTurn::Commits(commits) => {
                drive_commit_run(&ctx, commits, |rem| queue.push_front_commits(rem)).await;
            }
        }
    }
}
