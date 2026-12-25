//! Coalesced commit execution, atomic pre-submit cancellation cutoff (`F4`), incarnation fencing
//! (`F5`), causal live-text scheduling (`S2`), and zero-gap R48 replay handoff.

use std::sync::{Arc, Mutex, PoisonError};

use router_clock::ClockInstant;
use switchboard_session_log::SessionLogSessionInput;
use tokio::sync::oneshot;

use super::super::{
    BatchNotSaved, DurablePublicationOutcome, OrderedTurn, may_save,
    publish_context::{FULL_INBOX_WAIT, PublishContext},
    stored_events,
};
use crate::{
    RegistrationLookup, SessionLogWriter,
    owner_inbox::{
        HubPublicationFact, HubPublicationStamp, PlannedCommit, StagingRefused, tell_live_text,
    },
    session_log_writer::PendingSaveWork,
};

#[path = "durable_publication_commit_replay.rs"]
mod commit_replay;

use commit_replay::{
    EventRecord, append_events_and_records, push_live_at, replay_individually,
    resolve_registration, spawn_commit_offer, spawn_failed_outcome, submit_save,
};

#[cfg(test)]
pub(super) type AfterPlanHook = Mutex<Option<Box<dyn FnOnce() + Send>>>;

/// Atomic pre-submit cancellation gate shared between `StageTicket` and `QueuedCommit` (`F4`).
pub(super) enum CommitGateState {
    Pending(Option<PendingSaveWork>),
    Submitted,
    Cancelled,
}

pub(super) type CommitGate = Arc<Mutex<CommitGateState>>;

pub(super) struct QueuedCommit {
    pub(super) seq: u64,
    pub(super) stamp: HubPublicationStamp,
    pub(super) observed_at_seconds: i64,
    pub(super) facts: Vec<HubPublicationFact>,
    pub(super) gate: CommitGate,
    pub(super) turn: OrderedTurn,
    pub(super) context: PublishContext,
    pub(super) session: SessionLogSessionInput,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) registration: Arc<RegistrationLookup>,
    pub(super) reply: oneshot::Sender<DurablePublicationOutcome>,
}

fn gate_is_cancelled(gate: &CommitGate) -> bool {
    matches!(
        *gate.lock().unwrap_or_else(PoisonError::into_inner),
        CommitGateState::Cancelled
    )
}

fn cancel_gate(gate: &CommitGate) {
    let dropped = {
        let mut state = gate.lock().unwrap_or_else(PoisonError::into_inner);
        match std::mem::replace(&mut *state, CommitGateState::Cancelled) {
            CommitGateState::Pending(work) => work,
            CommitGateState::Submitted => {
                *state = CommitGateState::Submitted;
                None
            }
            CommitGateState::Cancelled => None,
        }
    };
    drop(dropped);
}

pub(super) struct StagedEntry {
    seq: u64,
    pub(super) stamp: HubPublicationStamp,
    pub(super) observed_at_seconds: i64,
    pub(super) raw_facts: Vec<HubPublicationFact>,
    gate: CommitGate,
    pub(super) turn: OrderedTurn,
    pub(super) context: PublishContext,
    pub(super) session: SessionLogSessionInput,
    pub(super) writer: Arc<SessionLogWriter>,
    pub(super) registration: Arc<RegistrationLookup>,
    pub(super) reply: oneshot::Sender<DurablePublicationOutcome>,
    planned: PlannedCommit,
    event_count: usize,
    original_queued_at: Option<ClockInstant>,
}

impl StagedEntry {
    fn into_queued_commit(self) -> QueuedCommit {
        QueuedCommit {
            seq: self.seq,
            stamp: self.stamp,
            observed_at_seconds: self.observed_at_seconds,
            facts: self.raw_facts,
            gate: self.gate,
            turn: self.turn,
            context: self.context,
            session: self.session,
            writer: self.writer,
            registration: self.registration,
            reply: self.reply,
        }
    }
}

/// Drops cancelled commits and refuses superseded commits before mutating state (`F4`, `F5`).
fn filter_live_commits(commits: Vec<QueuedCommit>) -> Vec<QueuedCommit> {
    let mut live = Vec::with_capacity(commits.len());
    for commit in commits {
        if gate_is_cancelled(&commit.gate) {
            continue;
        }
        if !commit
            .context
            .inbox
            .is_incarnation_current(commit.stamp.incarnation)
        {
            cancel_gate(&commit.gate);
            spawn_failed_outcome(
                commit.turn,
                commit.reply,
                DurablePublicationOutcome::Refused,
            );
            continue;
        }
        live.push(commit);
    }
    live
}

/// Atomically claims every staged entry (`Pending(work) -> Submitted`) if all are still live and
/// current; if any entry cancelled or was superseded, restores prior entries cleanly and returns
/// `Err(())` so the caller reverts in place and retries surviving entries (`F4`, `F5`).
fn claim_staged_for_submit(staged: &mut [StagedEntry]) -> Result<Vec<PendingSaveWork>, ()> {
    let mut claimed: Vec<(usize, Option<PendingSaveWork>)> = Vec::with_capacity(staged.len());
    for (idx, entry) in staged.iter_mut().enumerate() {
        let current = entry
            .context
            .inbox
            .is_incarnation_current(entry.stamp.incarnation);
        let outcome = {
            let mut state = entry.gate.lock().unwrap_or_else(PoisonError::into_inner);
            if !current {
                Err(())
            } else {
                match std::mem::replace(&mut *state, CommitGateState::Submitted) {
                    CommitGateState::Pending(work) => Ok(work),
                    CommitGateState::Cancelled => {
                        *state = CommitGateState::Cancelled;
                        Err(())
                    }
                    CommitGateState::Submitted => Ok(None),
                }
            }
        };
        match outcome {
            Ok(work) => {
                entry.original_queued_at = work.as_ref().map(PendingSaveWork::queued_at);
                claimed.push((idx, work));
            }
            Err(()) => {
                for (prev_idx, work) in claimed {
                    if let Some(prev) = staged.get_mut(prev_idx) {
                        let dropped = {
                            let mut state =
                                prev.gate.lock().unwrap_or_else(PoisonError::into_inner);
                            if prev.reply.is_closed() {
                                *state = CommitGateState::Cancelled;
                                work
                            } else {
                                *state = CommitGateState::Pending(work);
                                None
                            }
                        };
                        drop(dropped);
                        prev.original_queued_at = None;
                    }
                }
                return Err(());
            }
        }
    }
    Ok(claimed.into_iter().filter_map(|(_, work)| work).collect())
}

pub(super) async fn drive_commit_run(
    commits: Vec<QueuedCommit>,
    requeue: impl FnOnce(Vec<QueuedCommit>),
    #[cfg(test)] after_plan_hook: &AfterPlanHook,
) {
    let commits = filter_live_commits(commits);
    let Some(first) = commits.first() else {
        return;
    };
    let writer = Arc::clone(&first.writer);
    let session = first.session.clone();
    let registration = Arc::clone(&first.registration);

    // Resolve any uncached Central registration ONCE before taking `SessionHistory` (B4).
    let binding = if commits.iter().any(|commit| may_save(&commit.facts)) {
        resolve_registration(&registration).await
    } else {
        None
    };
    let commits = filter_live_commits(commits);
    if commits.is_empty() {
        return;
    }

    let hub = registration.hub();
    let mut history_lock = match &hub {
        Some(hub) => match hub
            .lock_staging_history(
                registration.session(),
                &writer,
                &session.session_key,
                FULL_INBOX_WAIT,
            )
            .await
        {
            Ok(lock) => Some(lock),
            Err(StagingRefused) => {
                for commit in commits {
                    cancel_gate(&commit.gate);
                    spawn_failed_outcome(
                        commit.turn,
                        commit.reply,
                        DurablePublicationOutcome::Refused,
                    );
                }
                return;
            }
        },
        None => None,
    };

    let mut pending = commits;
    let mut requeue = Some(requeue);
    let (mut staged, mut reservations, all_events, all_records, refused_tail) = 'stage_attempt: loop {
        let live = filter_live_commits(pending);
        if live.is_empty() {
            drop(history_lock);
            return;
        }
        let mut staged = Vec::with_capacity(live.len());
        let mut all_events = Vec::new();
        let mut all_records: Vec<EventRecord> = Vec::new();
        let mut refused_tail: Option<(OrderedTurn, oneshot::Sender<DurablePublicationOutcome>)> =
            None;

        let mut iter = live.into_iter();
        while let Some(commit) = iter.next() {
            let raw_facts = commit.facts.clone();
            let planned = match &mut history_lock {
                Some(lock) => match lock.stage_and_plan(commit.facts) {
                    Ok(planned) => planned,
                    Err(StagingRefused) => {
                        cancel_gate(&commit.gate);
                        refused_tail = Some((commit.turn, commit.reply));
                        if let Some(requeue_fn) = requeue.take() {
                            requeue_fn(iter.collect());
                        }
                        break;
                    }
                },
                None => PlannedCommit::unstaged(commit.facts),
            };
            let event_count = planned.events.len();
            commit.context.save.set_pending(event_count != 0);
            append_events_and_records(
                &writer,
                planned.events.iter().cloned(),
                &mut all_events,
                &mut all_records,
            );
            staged.push(StagedEntry {
                seq: commit.seq,
                stamp: commit.stamp,
                observed_at_seconds: commit.observed_at_seconds,
                raw_facts,
                gate: commit.gate,
                turn: commit.turn,
                context: commit.context,
                session: commit.session,
                writer: commit.writer,
                registration: commit.registration,
                reply: commit.reply,
                planned,
                event_count,
                original_queued_at: None,
            });
        }

        if staged.is_empty() {
            drop(history_lock);
            if let Some((turn, reply)) = refused_tail {
                spawn_failed_outcome(turn, reply, DurablePublicationOutcome::Refused);
            }
            return;
        }

        #[cfg(test)]
        if let Some(hook) = after_plan_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            hook();
        }

        // Atomic submit cutoff: claim all staged gates (`Pending -> Submitted`) while holding
        // `history_lock`, or roll back everything in place and retry surviving commits (`F4`, `F5`).
        match claim_staged_for_submit(&mut staged) {
            Ok(reservations) => {
                break 'stage_attempt (staged, reservations, all_events, all_records, refused_tail);
            }
            Err(()) => {
                let undos = staged
                    .iter_mut()
                    .map(|entry| std::mem::take(&mut entry.planned.undo))
                    .collect();
                if let Some(lock) = &mut history_lock {
                    lock.revert_in_place(undos);
                }
                if let Some((turn, reply)) = refused_tail {
                    spawn_failed_outcome(turn, reply, DurablePublicationOutcome::Refused);
                }
                let mut survivors = Vec::new();
                for entry in staged {
                    if gate_is_cancelled(&entry.gate) {
                        continue;
                    }
                    if !entry
                        .context
                        .inbox
                        .is_incarnation_current(entry.stamp.incarnation)
                    {
                        cancel_gate(&entry.gate);
                        spawn_failed_outcome(
                            entry.turn,
                            entry.reply,
                            DurablePublicationOutcome::Refused,
                        );
                        continue;
                    }
                    survivors.push(entry.into_queued_commit());
                }
                if survivors.is_empty() {
                    drop(history_lock);
                    return;
                }
                pending = survivors;
            }
        }
    };

    // Pure streaming run: no durable save needed, release history, tell live text, offer (B2, F1).
    if all_events.is_empty() {
        drop(history_lock);
        drop(reservations);
        for mut entry in staged {
            if !entry.planned.live.is_empty() {
                let steps = std::mem::take(&mut entry.planned.live)
                    .into_iter()
                    .map(|(_, step)| step)
                    .collect();
                tell_live_text(&writer, &session.session_key, steps);
            }
            let facts = std::mem::take(&mut entry.planned.facts);
            spawn_commit_offer(entry, facts, None);
        }
        if let Some((turn, reply)) = refused_tail {
            spawn_failed_outcome(turn, reply, DurablePublicationOutcome::Refused);
        }
        return;
    }

    // Submit the coalesced save while `SessionHistory` is held (B4), carrying live text at each
    // causal fact-level event-count boundary so `publish_saved` delivers it atomically (B2, S2).
    if reservations.is_empty() {
        reservations.push(writer.reserve_pending_work(session.session_key.clone()));
    }
    let mut live_at_event_count = Vec::new();
    let mut base_events = 0;
    for entry in &mut staged {
        for (local_offset, step) in std::mem::take(&mut entry.planned.live) {
            push_live_at(&mut live_at_event_count, base_events + local_offset, step);
        }
        base_events += entry.event_count;
    }
    // Hold a driver-owned continuity reservation across the writer-reply -> driver-wakeup handoff
    // on coalesced runs so `HealthState::unanswered_work` never empties before `LogRefused`
    // replay reservations exist (R48).
    let coalesced_hold = (staged.len() > 1)
        .then(|| {
            staged
                .iter()
                .filter_map(|entry| entry.original_queued_at)
                .min()
        })
        .flatten()
        .map(|ts| writer.reserve_pending_work_at(session.session_key.clone(), ts));
    let save = submit_save(
        &session,
        reservations,
        binding,
        all_events,
        live_at_event_count,
    );
    drop(history_lock);

    match save.committed(&registration).await {
        Ok(committed) => {
            drop(coalesced_hold);
            let mut stored = stored_events(&committed, all_records).into_iter();
            for mut entry in staged {
                let durable = (entry.event_count > 0)
                    .then(|| stored.by_ref().take(entry.event_count).collect());
                let facts = std::mem::take(&mut entry.planned.facts);
                spawn_commit_offer(entry, facts, durable);
            }
        }
        Err(BatchNotSaved::Unsaved(reason)) => {
            drop(coalesced_hold);
            tracing::warn!(%reason, "an owner batch was not saved to the session log");
            let mut undos = Vec::with_capacity(staged.len());
            let mut replies = Vec::with_capacity(staged.len());
            for entry in staged {
                undos.push(entry.planned.undo);
                replies.push((entry.turn, entry.reply));
            }
            if let Some(hub) = &hub {
                hub.revert_staged_commits(registration.session(), undos)
                    .await;
            }
            for (turn, reply) in replies {
                spawn_failed_outcome(turn, reply, DurablePublicationOutcome::Refused);
            }
        }
        Err(BatchNotSaved::LogRefused(refusal)) => {
            // Mint per-commit replay reservations with original timestamps BEFORE dropping
            // `coalesced_hold`, keeping continuous R48 age accounting across the handoff.
            let replay_reservations = (staged.len() > 1).then(|| {
                staged
                    .iter()
                    .map(|entry| {
                        entry.original_queued_at.map(|queued_at| {
                            writer.reserve_pending_work_at(session.session_key.clone(), queued_at)
                        })
                    })
                    .collect::<Vec<_>>()
            });
            drop(coalesced_hold);
            let undos = staged
                .iter_mut()
                .map(|entry| std::mem::take(&mut entry.planned.undo))
                .collect();
            if let Some(hub) = &hub {
                hub.revert_staged_commits(registration.session(), undos)
                    .await;
            }
            if let Some(replay_reservations) = replay_reservations {
                replay_individually(hub.as_ref(), staged, replay_reservations).await;
            } else {
                tracing::warn!(%refusal, "the session log refused an owner batch's facts");
                let only = staged.remove(0);
                spawn_failed_outcome(
                    only.turn,
                    only.reply,
                    DurablePublicationOutcome::LogRefused(refusal),
                );
            }
        }
    }

    if let Some((turn, reply)) = refused_tail {
        spawn_failed_outcome(turn, reply, DurablePublicationOutcome::Refused);
    }
}
