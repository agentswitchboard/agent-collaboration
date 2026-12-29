//! One ordered driver per session. The queue owns each commit independently of the caller.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use switchboard_session_log::SessionLogSessionInput;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{DurablePublicationOutcome, OrderedTurn, publish_context::PublishContext};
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

#[cfg(any(test, feature = "test-support"))]
use commit_run::AfterPlanHook;
use commit_run::{QueuedCommit, drive_commit_run};

/// Upper bound on how many consecutive normal commits coalesce into one SQLite save.
const MAX_COALESCED_COMMITS: usize = 64;

/// Inputs captured synchronously by `DurablePublisher::publish_commit` when enqueuing a commit.
pub(super) struct QueuedCommitInput {
    pub(super) save: Option<crate::session_saves::BatchSave>,
    pub(super) current: bool,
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

#[derive(Default)]
struct StageQueueState {
    active: bool,
    waiting: VecDeque<QueuedStage>,
}

/// Per-session FIFO single-flight queue driven by an on-demand detached Tokio task (`S1`, `F5`).
#[derive(Default)]
pub(super) struct StageQueue {
    state: Mutex<StageQueueState>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) after_plan_hook: AfterPlanHook,
    #[cfg(feature = "test-support")]
    pub(super) after_submit_hook: AfterPlanHook,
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
        build: impl FnOnce(oneshot::Sender<T>) -> QueuedStage,
    ) -> oneshot::Receiver<T> {
        let (reply, rx) = oneshot::channel();
        self.lock_state().waiting.push_back(build(reply));
        self.ensure_driver_started();
        rx
    }

    pub(super) fn enqueue_commit(
        self: &Arc<Self>,
        input: QueuedCommitInput,
    ) -> oneshot::Receiver<DurablePublicationOutcome> {
        self.enqueue(|reply| {
            QueuedStage::Commit(Box::new(QueuedCommit {
                input,
                reply,
                attempt: None,
                individual: false,
            }))
        })
    }

    pub(super) fn enqueue_rebase(
        self: &Arc<Self>,
        incarnation: Uuid,
        inbox: HubSessionInbox,
        baseline: HubPublicationBaseline,
        writer: Arc<SessionLogWriter>,
        registration: Arc<RegistrationLookup>,
    ) -> oneshot::Receiver<Result<(), StagingRefused>> {
        self.enqueue(|reply| {
            QueuedStage::Rebase(Box::new(QueuedRebase {
                incarnation,
                inbox,
                baseline,
                writer,
                registration,
                reply,
            }))
        })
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
        let mut state = self.lock_state();
        match state.waiting.pop_front() {
            None => {
                state.active = false;
                None
            }
            Some(QueuedStage::Rebase(rebase)) => Some(DriverTurn::Rebase(rebase)),
            Some(QueuedStage::Commit(first)) => {
                let incarnation = first.input.stamp.incarnation;
                let boundary = first.individual || is_boundary_commit(&first.input.facts);
                let mut commits = vec![*first];
                while !boundary
                    && commits.len() < MAX_COALESCED_COMMITS
                    && matches!(state.waiting.front(), Some(QueuedStage::Commit(next))
                        if !next.individual && next.input.stamp.incarnation == incarnation
                            && !is_boundary_commit(&next.input.facts))
                {
                    if let Some(QueuedStage::Commit(next)) = state.waiting.pop_front() {
                        commits.push(*next);
                    }
                }
                Some(DriverTurn::Commits(commits))
            }
        }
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
            HubPublicationFact::ReplayBoundary
                | HubPublicationFact::PartialReplayBoundary
                | HubPublicationFact::HistoryUnavailable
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
                            let saves = rebase.inbox.saves();
                            tokio::select! {
                                biased;
                                () = saves.stop_now.cancelled() => Err(StagingRefused),
                                () = rebase.inbox.closed() => Err(StagingRefused),
                                () = rebase.writer.closed() => Err(StagingRefused),
                                result = hub.stage_owner_rebase(rebase.registration.session(), rebase.incarnation, &rebase.inbox, &rebase.baseline) => result,
                            }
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
                    #[cfg(any(test, feature = "test-support"))]
                    &queue.after_plan_hook,
                    #[cfg(feature = "test-support")]
                    &queue.after_submit_hook,
                )
                .await;
            }
        }
    }
}
