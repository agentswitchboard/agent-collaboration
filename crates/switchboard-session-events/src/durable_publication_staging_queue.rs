//! Single-flight coalesced staging and save queue for one session owner (DEL-12, B1–B5, R47/R48).
//!
//! At most one SQLite save is ever in flight per session (`B1`), while back-to-back normal
//! commits waiting behind that save coalesce into one combined `WriterRequest::Events` commit
//! so fast bursts never stall behind serial fsyncs. Boundary items (`Rebase`, `ReplayBoundary`,
//! `HistoryUnavailable`) run alone. If a coalesced save hits `LogRefused`, SQLite rolls back the
//! savepoint atomically, `log_record` reverts in reverse order, and each already-staged commit
//! replays individually against the confirmed/reverted `log_record` without double-allocating any
//! item id or place.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventId, SessionLogEventPayload, SessionLogEventRefusal,
    SessionLogSessionInput, SessionRegistrationBinding, StoredSessionLogEvent,
};
use tokio::sync::{Notify, oneshot};

use super::{
    BatchNotSaved, LastingSave, may_save, publish_context::FULL_INBOX_WAIT, stored_events,
};
use crate::{
    ProviderSessionEventHub, RegistrationLookup, SessionLogWriter,
    owner_inbox::{
        HubPublicationBaseline, HubPublicationFact, HubSessionInbox, PlannedCommit, StagingRefused,
        tell_live_text,
    },
    registration_lookup::RegistrationForSave,
    session_log_writer::PendingSaveWork,
};

/// Upper bound on how many consecutive normal commits coalesce into one SQLite save.
const MAX_COALESCED_COMMITS: usize = 64;

type EventRecord = (SessionLogEventId, String, SessionLogEventPayload);

/// Result of staging (and saving, when needed) one commit through [`StageQueue`].
pub(super) enum StagedCommitOutcome {
    Ready {
        facts: Vec<HubPublicationFact>,
        durable: Option<Vec<StoredSessionLogEvent>>,
    },
    LogRefused(SessionLogEventRefusal),
    Unsaved(String),
    Refused,
}

/// Shared handles each leader turn needs to stage and commit against the session log.
pub(super) struct StageDriverContext {
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) session: SessionLogSessionInput,
    pub(super) registration: Arc<RegistrationLookup>,
}

struct QueuedCommit {
    seq: u64,
    facts: Vec<HubPublicationFact>,
    reserved: Option<PendingSaveWork>,
    reply: oneshot::Sender<StagedCommitOutcome>,
}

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

/// Per-session FIFO single-flight queue with cancellation-safe leader election.
#[derive(Default)]
pub(super) struct StageQueue {
    state: Mutex<StageQueueState>,
    notify: Notify,
}

/// Removes a still-waiting entry (and immediately drops its `PendingSaveWork`) if the caller's
/// future is dropped before a leader pops it from `waiting` (R48).
pub(super) struct StageTicket<T> {
    queue: Arc<StageQueue>,
    seq: u64,
    rx: oneshot::Receiver<T>,
}

impl<T> Drop for StageTicket<T> {
    fn drop(&mut self) {
        let removed = {
            let mut state = self.queue.lock_state();
            state
                .waiting
                .iter()
                .position(|entry| entry.seq() == self.seq)
                .and_then(|index| state.waiting.remove(index))
        };
        // Drop outside the queue lock so `PendingSaveWork::drop` never nests locks.
        drop(removed);
    }
}

/// Releases `active` and wakes the next waiting caller even if the active driver is cancelled.
struct ActiveDriverGuard {
    queue: Arc<StageQueue>,
}

impl Drop for ActiveDriverGuard {
    fn drop(&mut self) {
        self.queue.lock_state().active = false;
        self.queue.notify.notify_one();
    }
}

impl StageQueue {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, StageQueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enqueue<T>(
        self: &Arc<Self>,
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
        }
    }

    /// Enqueues a commit synchronously in owner order before returning its future.
    pub(super) fn enqueue_commit(
        self: &Arc<Self>,
        facts: Vec<HubPublicationFact>,
        reserved: Option<PendingSaveWork>,
    ) -> StageTicket<StagedCommitOutcome> {
        self.enqueue(|seq, reply| {
            QueuedStage::Commit(QueuedCommit {
                seq,
                facts,
                reserved,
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
        self.enqueue(|seq, reply| {
            QueuedStage::Rebase(Box::new(QueuedRebase {
                seq,
                inbox,
                baseline,
                reply,
            }))
        })
    }

    /// Drives the queue as leader when idle, or waits until `ticket` is answered or leadership opens.
    pub(super) async fn drive_until_answered<T>(
        self: &Arc<Self>,
        mut ticket: StageTicket<T>,
        ctx: &StageDriverContext,
    ) -> Option<T> {
        loop {
            if let Ok(outcome) = ticket.rx.try_recv() {
                return Some(outcome);
            }
            // Register interest before checking `state.active` so a concurrent guard drop
            // between releasing `state` and awaiting `notified` can never lose a wakeup.
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let became_leader = {
                let mut state = self.lock_state();
                let idle = !state.active;
                if idle {
                    state.active = true;
                }
                idle
            };
            if became_leader {
                let guard = ActiveDriverGuard {
                    queue: Arc::clone(self),
                };
                drive_one_turn(self, ctx).await;
                drop(guard);
                continue;
            }
            tokio::select! {
                biased;
                outcome = &mut ticket.rx => return outcome.ok(),
                () = notified => {}
            }
        }
    }

    fn pop_next_turn(&self) -> Option<DriverTurn> {
        let mut state = self.lock_state();
        while state.waiting.front().is_some_and(QueuedStage::is_closed) {
            let _dropped = state.waiting.pop_front();
        }
        match state.waiting.pop_front()? {
            QueuedStage::Rebase(rebase) => Some(DriverTurn::Rebase(rebase)),
            QueuedStage::Commit(first_commit) => {
                let boundary = is_boundary_commit(&first_commit.facts);
                let mut commits = vec![first_commit];
                if !boundary {
                    while commits.len() < MAX_COALESCED_COMMITS {
                        while state.waiting.front().is_some_and(QueuedStage::is_closed) {
                            let _dropped = state.waiting.pop_front();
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

async fn drive_one_turn(queue: &StageQueue, ctx: &StageDriverContext) {
    let Some(turn) = queue.pop_next_turn() else {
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
        DriverTurn::Commits(commits) => drive_commit_run(queue, ctx, commits).await,
    }
}

async fn resolve_registration_if_needed(
    registration: &RegistrationLookup,
    needed: bool,
) -> Option<SessionRegistrationBinding> {
    if !needed {
        return None;
    }
    match registration.for_save_now() {
        RegistrationForSave::Ready(binding) => binding,
        RegistrationForSave::NeedsLookup => registration.resolve_for_save().await,
    }
}

struct StagedEntry {
    reply: oneshot::Sender<StagedCommitOutcome>,
    planned: PlannedCommit,
    event_count: usize,
}

async fn drive_commit_run(
    queue: &StageQueue,
    ctx: &StageDriverContext,
    commits: Vec<QueuedCommit>,
) {
    // Resolve any uncached Central registration ONCE before taking `SessionHistory` (B4).
    let any_may_save = commits.iter().any(|commit| may_save(&commit.facts));
    let binding = resolve_registration_if_needed(&ctx.registration, any_may_save).await;

    let hub = ctx.registration.hub();
    let mut history_lock = match &hub {
        Some(hub) => match hub
            .lock_staging_history(
                ctx.registration.session(),
                &ctx.writer,
                &ctx.session.session_key,
                FULL_INBOX_WAIT,
            )
            .await
        {
            Ok(lock) => Some(lock),
            Err(StagingRefused) => {
                for commit in commits {
                    drop(commit.reserved);
                    let _caller_gone = commit.reply.send(StagedCommitOutcome::Refused);
                }
                return;
            }
        },
        None => None,
    };

    let mut staged = Vec::with_capacity(commits.len());
    let mut reservations = Vec::with_capacity(commits.len());
    let mut all_events = Vec::new();
    let mut all_records: Vec<EventRecord> = Vec::new();
    let mut refused_tail: Option<oneshot::Sender<StagedCommitOutcome>> = None;

    let mut iter = commits.into_iter();
    while let Some(commit) = iter.next() {
        let planned = match &mut history_lock {
            Some(lock) => match lock.stage_and_plan(commit.facts) {
                Ok(planned) => planned,
                Err(StagingRefused) => {
                    drop(commit.reserved);
                    refused_tail = Some(commit.reply);
                    let remaining: Vec<QueuedCommit> = iter.collect();
                    queue.push_front_commits(remaining);
                    break;
                }
            },
            None => PlannedCommit::unstaged(commit.facts),
        };
        if let Some(reserved) = commit.reserved {
            reservations.push(reserved);
        }
        let event_count = planned.events.len();
        append_events_and_records(
            &ctx.writer,
            planned.events.iter().cloned(),
            &mut all_events,
            &mut all_records,
        );
        staged.push(StagedEntry {
            reply: commit.reply,
            planned,
            event_count,
        });
    }

    // Pure streaming run: no durable save needed, release history and tell live text now (B2).
    if all_events.is_empty() {
        drop(history_lock);
        drop(reservations);
        for entry in staged {
            if !entry.planned.live.is_empty() {
                tell_live_text(&ctx.writer, &ctx.session.session_key, entry.planned.live);
            }
            let _ = entry.reply.send(StagedCommitOutcome::Ready {
                facts: entry.planned.facts,
                durable: None,
            });
        }
        if let Some(reply) = refused_tail {
            let _caller_gone = reply.send(StagedCommitOutcome::Refused);
        }
        return;
    }

    // Submit the single coalesced SQLite save WHILE `SessionHistory` is still held (B4).
    if reservations.is_empty() {
        reservations.push(
            ctx.writer
                .reserve_pending_work(ctx.session.session_key.clone()),
        );
    }
    let carries_registration = binding.is_some();
    let save = LastingSave {
        receipt: PendingSaveWork::submit_coalesced_events_with_registration(
            reservations,
            Some(ctx.session.clone()),
            binding,
            all_events,
        ),
        carries_registration,
    };
    drop(history_lock);

    match save.committed(&ctx.registration).await {
        Ok(committed) => {
            let mut stored = stored_events(&committed, all_records).into_iter();
            for entry in staged {
                let durable = (entry.event_count > 0)
                    .then(|| stored.by_ref().take(entry.event_count).collect());
                if !entry.planned.live.is_empty() {
                    tell_live_text(&ctx.writer, &ctx.session.session_key, entry.planned.live);
                }
                let _ = entry.reply.send(StagedCommitOutcome::Ready {
                    facts: entry.planned.facts,
                    durable,
                });
            }
        }
        Err(BatchNotSaved::Unsaved(reason)) => {
            let (undos, replies): (Vec<_>, Vec<_>) = staged
                .into_iter()
                .map(|entry| (entry.planned.undo, entry.reply))
                .unzip();
            if let Some(hub) = &hub {
                hub.revert_staged_logs(ctx.registration.session(), undos)
                    .await;
            }
            for reply in replies {
                let _caller_gone = reply.send(StagedCommitOutcome::Unsaved(reason.clone()));
            }
        }
        Err(BatchNotSaved::LogRefused(refusal)) => {
            let undos = staged
                .iter_mut()
                .map(|entry| {
                    entry.planned.live.clear();
                    std::mem::take(&mut entry.planned.undo)
                })
                .collect();
            if let Some(hub) = &hub {
                hub.revert_staged_logs(ctx.registration.session(), undos)
                    .await;
            }
            if staged.len() == 1 {
                let entry = staged.remove(0);
                let _caller_gone = entry.reply.send(StagedCommitOutcome::LogRefused(refusal));
            } else {
                // SQLite rolled back the coalesced savepoint atomically: replay each commit one
                // by one against the confirmed/reverted `log_record` (B1, B2).
                replay_individually(hub.as_ref(), ctx, staged).await;
            }
        }
    }

    if let Some(reply) = refused_tail {
        let _caller_gone = reply.send(StagedCommitOutcome::Refused);
    }
}

fn append_events_and_records(
    writer: &SessionLogWriter,
    planned: impl IntoIterator<
        Item = (
            SessionLogEventPayload,
            switchboard_session_log::SessionLogEventContext,
        ),
    >,
    events: &mut Vec<NewSessionLogEvent>,
    records: &mut Vec<EventRecord>,
) {
    for (payload, context) in planned {
        let event = NewSessionLogEvent {
            context,
            ..writer.new_event(payload)
        };
        records.push((
            event.event_id.clone(),
            event.request_id.clone(),
            event.payload.clone(),
        ));
        events.push(event);
    }
}

async fn replay_individually(
    hub: Option<&Arc<ProviderSessionEventHub>>,
    ctx: &StageDriverContext,
    entries: Vec<StagedEntry>,
) {
    for entry in entries {
        let binding = resolve_registration_if_needed(&ctx.registration, true).await;
        let (mut lock, plan_events, plan_live, plan_undo) = match hub {
            Some(hub) => {
                let Some(mut lock) = hub.lock_replan_history(ctx.registration.session()).await
                else {
                    let _ = entry.reply.send(StagedCommitOutcome::Refused);
                    continue;
                };
                let plan = lock.replan_staged(entry.planned.steps);
                (Some(lock), plan.events, plan.live, plan.undo)
            }
            None => (None, entry.planned.events, Vec::new(), entry.planned.undo),
        };
        if plan_events.is_empty() {
            drop(lock);
            if !plan_live.is_empty() {
                tell_live_text(&ctx.writer, &ctx.session.session_key, plan_live);
            }
            let _ = entry.reply.send(StagedCommitOutcome::Ready {
                facts: entry.planned.facts,
                durable: None,
            });
            continue;
        }
        let mut events = Vec::with_capacity(plan_events.len());
        let mut records = Vec::with_capacity(plan_events.len());
        append_events_and_records(&ctx.writer, plan_events, &mut events, &mut records);
        let reserved = ctx
            .writer
            .reserve_pending_work(ctx.session.session_key.clone());
        let carries_registration = binding.is_some();
        let save = LastingSave {
            receipt: reserved.submit_events_with_registration(
                Some(ctx.session.clone()),
                binding,
                events,
            ),
            carries_registration,
        };
        drop(lock.take());
        match save.committed(&ctx.registration).await {
            Ok(committed) => {
                if !plan_live.is_empty() {
                    tell_live_text(&ctx.writer, &ctx.session.session_key, plan_live);
                }
                let _ = entry.reply.send(StagedCommitOutcome::Ready {
                    facts: entry.planned.facts,
                    durable: Some(stored_events(&committed, records)),
                });
            }
            Err(error) => {
                drop(plan_live);
                if let Some(hub) = hub {
                    hub.revert_staged_logs(ctx.registration.session(), vec![plan_undo])
                        .await;
                }
                let outcome = match error {
                    BatchNotSaved::LogRefused(refusal) => StagedCommitOutcome::LogRefused(refusal),
                    BatchNotSaved::Unsaved(reason) => StagedCommitOutcome::Unsaved(reason),
                };
                let _ = entry.reply.send(outcome);
            }
        }
    }
}
