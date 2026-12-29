//! The session queue owns accepted batches through staging, retries and hub offers.
use super::super::stored_events;
use super::{DurablePublicationOutcome, QueuedCommitInput};
use crate::{
    RecordingBehindReason, SessionLogCommitFailure, SessionLogCommitted, SessionLogEventRefusal,
    SessionLogWriter, SessionSaves,
    owner_inbox::{PlannedCommit, StagingRefused, tell_live_text},
    save_machine::{GiveUpReason, SaveAttempt, SaveRefusal},
    session_log_writer::{LiveTextStep, PendingSaveWork},
    session_saves::RetryDelay,
};
use std::sync::Arc;
use switchboard_session_log::{NewSessionLogEvent, SessionRegistrationBinding};
use tokio::sync::oneshot;

#[path = "durable_publication_commit_replay.rs"]
mod commit_replay;
use commit_replay::{
    EventRecord, append_events_and_records, push_live_at, resolve_registration, spawn_commit_offer,
    spawn_failed_outcome,
};

#[cfg(any(test, feature = "test-support"))]
pub(super) type AfterPlanHook = std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>;

pub(super) struct QueuedCommit {
    pub(super) input: QueuedCommitInput,
    pub(super) reply: oneshot::Sender<DurablePublicationOutcome>,
    pub(super) attempt: Option<SaveAttempt>,
    pub(super) individual: bool,
}

impl QueuedCommit {
    fn end(self, why: Result<SaveRefusal, GiveUpReason>) {
        if let Some(save) = self.input.save {
            let saves = self.input.context.inbox.saves();
            match why {
                Ok(reason) => saves.refuse(save.key, reason),
                Err(reason) => saves.give_up(save.key, reason),
            }
        }
        spawn_failed_outcome(
            self.input.turn,
            self.reply,
            DurablePublicationOutcome::NotShown,
        );
    }
}

struct StagedEntry {
    commit: QueuedCommit,
    planned: PlannedCommit,
    count: usize,
}

struct StagedEntries {
    first: StagedEntry,
    rest: Vec<StagedEntry>,
}

impl StagedEntries {
    fn iter_mut(&mut self) -> impl Iterator<Item = &mut StagedEntry> {
        std::iter::once(&mut self.first).chain(&mut self.rest)
    }

    fn into_ordered_entries(self) -> impl Iterator<Item = StagedEntry> {
        std::iter::once(self.first).chain(self.rest)
    }
}

struct CommitRun {
    entries: StagedEntries,
    events: Vec<NewSessionLogEvent>,
    records: Vec<EventRecord>,
    live: Vec<(usize, Vec<LiveTextStep>)>,
    binding: Option<SessionRegistrationBinding>,
    saves: Arc<SessionSaves>,
}

type Receipt = Result<
    oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>,
    SessionLogCommitFailure,
>;

impl CommitRun {
    fn begin_attempt(&mut self) {
        for entry in self.entries.iter_mut() {
            let commit = &mut entry.commit;
            if entry.count > 0
                && commit.attempt.is_none()
                && let Some(save) = &commit.input.save
            {
                commit.attempt = self.saves.update(|book| {
                    book.resolve_candidate(save.key, true);
                    book.writing(save.key)
                });
            }
        }
    }
    fn submit(&mut self) -> Receipt {
        self.begin_attempt();
        let first = &self.entries.first.commit.input;
        // The originals stay counted for D41 during failed attempts and lookups.
        let reservation = first.reserved.as_ref().map_or_else(
            || {
                first
                    .writer
                    .reserve_pending_work(first.session.session_key.clone())
            },
            |work| {
                first
                    .writer
                    .reserve_pending_work_at(first.session.session_key.clone(), work.queued_at())
            },
        );
        PendingSaveWork::submit_coalesced_events_with_registration(
            vec![reservation],
            Some(first.session.clone()),
            self.binding.clone(),
            self.events.clone(),
            self.live.clone(),
        )
    }

    fn retry(&mut self, reason: RecordingBehindReason) {
        for entry in self.entries.iter_mut() {
            if entry.count == 0 {
                continue;
            }
            if let (Some(save), Some(attempt)) =
                (&entry.commit.input.save, entry.commit.attempt.take())
            {
                self.saves
                    .update(|book| book.retry(save.key, attempt, reason));
            }
        }
    }

    fn complete(self, confirmed: Option<SessionLogCommitted>) {
        let mut stored = confirmed
            .as_ref()
            .map(|receipt| stored_events(receipt, self.records))
            .unwrap_or_default()
            .into_iter();
        for mut entry in self.entries.into_ordered_entries() {
            entry.planned.undo.0.confirm_tools();
            let commit = &mut entry.commit;
            if let Some(save) = &commit.input.save {
                if let Some(attempt) = commit.attempt {
                    self.saves.update(|book| book.saved(save.key, attempt));
                } else {
                    self.saves
                        .update(|book| book.resolve_candidate(save.key, false));
                    commit.input.save = None;
                }
            }
            drop(commit.input.reserved.take());
            let durable = (entry.count > 0).then(|| stored.by_ref().take(entry.count).collect());
            spawn_commit_offer(entry.commit, entry.planned.facts, durable);
        }
    }

    // An adopted echo can have been saved by its command while the file was
    // unavailable. Preserve every other event id and each batch boundary.
    fn omit_adopted(&mut self, indices: &[usize]) {
        let mut offset = 0;
        for entry in self.entries.iter_mut() {
            let end = offset + entry.count;
            entry.count -= indices
                .iter()
                .filter(|i| (offset..end).contains(*i))
                .count();
            offset = end;
        }
        for (position, _) in &mut self.live {
            *position -= indices.iter().filter(|i| **i < *position).count();
        }
        for &index in indices.iter().rev() {
            self.events.remove(index);
            self.records.remove(index);
        }
    }
}

async fn during_wait<T>(
    saves: &SessionSaves,
    writer: &SessionLogWriter,
    work: impl Future<Output = T>,
) -> Result<T, GiveUpReason> {
    if writer.is_closed() {
        return Err(GiveUpReason::WriterEnded);
    }
    tokio::select! {
        biased;
        () = saves.stop_now.cancelled() => Err(GiveUpReason::SecondStop),
        () = writer.closed() => Err(GiveUpReason::WriterEnded),
        result = work => Ok(result),
    }
}

enum WriteResult {
    Confirmed(Option<SessionLogCommitted>),
    Refused(SessionLogEventRefusal),
}

impl CommitRun {
    async fn commit(&mut self, mut receipt: Receipt) -> Result<WriteResult, GiveUpReason> {
        let first = &self.entries.first.commit.input;
        let writer = first.writer.clone();
        let session = first.session.session_key.clone();
        let registration = first.registration.clone();
        let mut delays = RetryDelay::default();
        loop {
            // Once submitted the real writer must answer, even on a second stop.
            let outcome = match receipt {
                Ok(answer) => answer
                    .await
                    .unwrap_or(Err(SessionLogCommitFailure::WriterStopped)),
                Err(err) => Err(err),
            };
            let refusal = match outcome {
                Ok(saved) => {
                    if self.binding.is_some() {
                        registration.bound_by_save();
                    }
                    return Ok(WriteResult::Confirmed(Some(saved)));
                }
                Err(SessionLogCommitFailure::WriterStopped) => {
                    return Err(GiveUpReason::WriterEnded);
                }
                Err(SessionLogCommitFailure::NotSaved(reason)) => {
                    self.retry(reason);
                    None
                }
                Err(SessionLogCommitFailure::Refused(reason)) => Some(reason),
            };
            let mut pause = refusal.is_none();
            loop {
                if pause {
                    during_wait(
                        &self.saves,
                        &writer,
                        writer.clock().sleep_for(delays.next_pause()),
                    )
                    .await?;
                }
                pause = true;
                // A failed read proves nothing. Never submit again until the
                // previous attempt is known absent from the durable log.
                match during_wait(
                    &self.saves,
                    &writer,
                    writer.lookup_commit(&session, &self.events),
                )
                .await?
                {
                    Err(error) => {
                        tracing::warn!(%error, "session log could not confirm the preceding write");
                        continue;
                    }
                    Ok(Some(saved)) => {
                        self.begin_attempt();
                        if self.binding.is_some() {
                            registration.bound_by_save();
                        }
                        return Ok(WriteResult::Confirmed(Some(saved)));
                    }
                    Ok(None) => {}
                }
                let Ok(adopted) = during_wait(
                    &self.saves,
                    &writer,
                    crate::retry_adopted_items::adopted_events(&writer, &session, &self.events),
                )
                .await?
                else {
                    continue;
                };
                if adopted.is_empty() {
                    if let Some(reason) = refusal {
                        if reason == SessionLogEventRefusal::DuplicateEventId {
                            tracing::warn!(target: "session_access",
                                session_id = registration.session().session_id.as_str(),
                                "session log reported a duplicate event id but lookup found no matching write"
                            );
                            continue;
                        }
                        return Ok(WriteResult::Refused(reason));
                    }
                } else {
                    self.begin_attempt();
                    self.omit_adopted(&adopted);
                    if self.events.is_empty() {
                        return Ok(WriteResult::Confirmed(None));
                    }
                }
                receipt = self.submit();
                break;
            }
        }
    }
}

pub(super) async fn drive_commit_run(
    commits: Vec<QueuedCommit>,
    requeue: impl FnOnce(Vec<QueuedCommit>),
    #[cfg(any(test, feature = "test-support"))] after_plan_hook: &AfterPlanHook,
    #[cfg(feature = "test-support")] after_submit_hook: &AfterPlanHook,
) {
    let mut live = Vec::new();
    for commit in commits {
        if commit.input.current {
            live.push(commit);
        } else {
            commit.end(Ok(SaveRefusal::SupersededBeforeIntake));
        }
    }
    let Some(first) = live.first() else {
        return;
    };
    let writer = first.input.writer.clone();
    let saves = first.input.context.inbox.saves();
    let registration = first.input.registration.clone();
    let hub = registration.hub();
    let key = first.input.session.session_key.clone();
    let prepare = async {
        let binding = if live.iter().any(|c| c.input.save.is_some()) {
            resolve_registration(&registration).await
        } else {
            None
        };
        let mut delay = RetryDelay::default();
        let history = if let Some(hub) = &hub {
            loop {
                match hub
                    .lock_staging_history(registration.session(), &writer, &key)
                    .await
                {
                    Ok(lock) => break Some(lock),
                    Err(StagingRefused) => writer.clock().sleep_for(delay.next_pause()).await,
                }
            }
        } else {
            None
        };
        (binding, history)
    };
    let (binding, mut history) = match during_wait(&saves, &writer, prepare).await {
        Err(reason) => {
            for entry in live {
                entry.end(Err(reason));
            }
            return;
        }
        Ok(ready) => ready,
    };
    let mut entries: Option<StagedEntries> = None;
    let mut events = Vec::new();
    let mut records = Vec::new();
    let mut live_steps = Vec::new();
    let mut remaining = live.into_iter();
    for commit in remaining.by_ref() {
        let facts = commit.input.facts.clone();
        let mut planned = match &mut history {
            Some(lock) => match lock.stage_and_plan(facts) {
                Ok(plan) => plan,
                Err(StagingRefused) => {
                    commit.end(Ok(SaveRefusal::Unplaceable));
                    break;
                }
            },
            None => PlannedCommit::unstaged(facts),
        };
        planned.correlate_turn_inputs();
        let replay = std::mem::take(&mut planned.replay);
        if !replay.is_empty() && planned.events.is_empty() {
            match writer.refill_or_backfill(&key, replay).await {
                Ok(batch) => planned.events = batch,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "could not compare the saved session with the load replay"
                    );
                    drop(history);
                    if let Some(hub) = &hub {
                        hub.revert_staged_commits(registration.session(), vec![planned.undo])
                            .await;
                    }
                    commit.end(Ok(SaveRefusal::Unplaceable));
                    requeue(remaining.collect());
                    return;
                }
            }
        }
        let count = planned.events.len();
        // A live edit can become the opening on replay. Keep its original
        // place in the stopping door's wait until the group is settled.
        let base = events.len();
        append_events_and_records(&writer, planned.events.drain(..), &mut events, &mut records);
        for (offset, step) in planned.live.drain(..) {
            push_live_at(&mut live_steps, base + offset, step);
        }
        let entry = StagedEntry {
            commit,
            planned,
            count,
        };
        match &mut entries {
            Some(staged) => staged.rest.push(entry),
            None => {
                entries = Some(StagedEntries {
                    first: entry,
                    rest: Vec::new(),
                })
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = after_plan_hook
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        hook();
    }
    let Some(entries) = entries else {
        drop(history);
        requeue(remaining.collect());
        return;
    };
    let mut run = CommitRun {
        entries,
        events,
        records,
        live: live_steps,
        binding,
        saves,
    };
    if run.events.is_empty() {
        drop(history);
        for (_, steps) in std::mem::take(&mut run.live) {
            tell_live_text(&writer, &key, steps);
        }
        run.complete(None);
        requeue(remaining.collect());
        return;
    }
    // Submit before releasing the allocator, then never hold history over disk I/O.
    let receipt = run.submit();
    drop(history);
    #[cfg(feature = "test-support")]
    if let Some(hook) = after_submit_hook
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        hook();
    }
    let failure = match run.commit(receipt).await {
        Ok(WriteResult::Confirmed(saved)) => {
            run.complete(saved);
            requeue(remaining.collect());
            return;
        }
        Ok(WriteResult::Refused(reason)) => Ok(SaveRefusal::Log(reason)),
        Err(reason) => Err(reason),
    };
    if let Some(hub) = hub {
        let undos = run
            .entries
            .iter_mut()
            .map(|entry| std::mem::take(&mut entry.planned.undo))
            .collect();
        // A second stop or a dead writer must not strand a rollback on blocked history.
        tokio::select! {
            biased;
            () = hub.revert_staged_commits(registration.session(), undos) => {}
            () = run.saves.stop_now.cancelled() => {}
            () = writer.closed() => {}
        }
    }
    let mut replay = Vec::new();
    let grouped = !run.entries.rest.is_empty();
    for entry in run.entries.into_ordered_entries() {
        let mut commit = entry.commit;
        if grouped && failure.is_ok() {
            // Only individual replay can establish which member violated a log rule.
            commit.individual = true;
            replay.push(commit);
        } else {
            if entry.count == 0
                && commit.attempt.is_none()
                && let Some(candidate) = commit.input.save.take()
            {
                run.saves
                    .update(|book| book.resolve_candidate(candidate.key, false));
            }
            commit.end(failure);
        }
    }
    replay.extend(remaining);
    requeue(replay);
}
