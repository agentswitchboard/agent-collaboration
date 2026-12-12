//! Coalesced commit execution, causal live-text scheduling (`S2`), and per-commit `LogRefused`
//! replay with R48 original-timestamp continuity for one session's [`super::StageQueue`].

use std::sync::{Arc, Mutex, PoisonError};

use router_clock::ClockInstant;
use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventId, SessionLogEventPayload, SessionLogEventRefusal,
    SessionLogSessionInput, SessionRegistrationBinding, StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use super::super::{
    BatchNotSaved, LastingSave, may_save, publish_context::FULL_INBOX_WAIT, stored_events,
};
use crate::{
    ProviderSessionEventHub, RegistrationLookup, SessionLogWriter,
    owner_inbox::{HubPublicationFact, PlannedCommit, StagingRefused, tell_live_text},
    registration_lookup::RegistrationForSave,
    session_log_writer::{LiveTextStep, PendingSaveWork},
};

type EventRecord = (SessionLogEventId, String, SessionLogEventPayload);

/// Result of staging (and saving, when needed) one commit through the staging queue.
pub(in super::super) enum StagedCommitOutcome {
    Ready {
        facts: Vec<HubPublicationFact>,
        durable: Option<Vec<StoredSessionLogEvent>>,
    },
    LogRefused(SessionLogEventRefusal),
    Unsaved(String),
    Refused,
}

/// Shared handles the detached queue driver needs to stage and commit against the session log.
#[derive(Clone)]
pub(in super::super) struct StageDriverContext {
    pub(in super::super) writer: Arc<SessionLogWriter>,
    pub(in super::super) session: SessionLogSessionInput,
    pub(in super::super) registration: Arc<RegistrationLookup>,
}

pub(super) type SharedReservation = Arc<Mutex<Option<PendingSaveWork>>>;

pub(super) struct QueuedCommit {
    pub(super) seq: u64,
    pub(super) facts: Vec<HubPublicationFact>,
    pub(super) reserved: Option<SharedReservation>,
    pub(super) reply: oneshot::Sender<StagedCommitOutcome>,
}

impl QueuedCommit {
    pub(super) fn take_reserved(&self) -> Option<PendingSaveWork> {
        self.reserved
            .as_ref()
            .and_then(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take())
    }
}

struct StagedEntry {
    reply: oneshot::Sender<StagedCommitOutcome>,
    planned: PlannedCommit,
    event_count: usize,
    original_queued_at: Option<ClockInstant>,
}

fn push_live_at(
    live_at_event_count: &mut Vec<(usize, Vec<LiveTextStep>)>,
    event_count: usize,
    step: LiveTextStep,
) {
    if let Some((last_count, steps)) = live_at_event_count.last_mut()
        && *last_count == event_count
    {
        steps.push(step);
    } else {
        live_at_event_count.push((event_count, vec![step]));
    }
}

async fn resolve_registration(
    registration: &RegistrationLookup,
) -> Option<SessionRegistrationBinding> {
    match registration.for_save_now() {
        RegistrationForSave::Ready(binding) => binding,
        RegistrationForSave::NeedsLookup => registration.resolve_for_save().await,
    }
}

pub(super) async fn drive_commit_run(
    ctx: &StageDriverContext,
    mut commits: Vec<QueuedCommit>,
    requeue: impl FnOnce(Vec<QueuedCommit>),
) {
    // Resolve any uncached Central registration ONCE before taking `SessionHistory` (B4).
    let binding = if commits.iter().any(|commit| may_save(&commit.facts)) {
        resolve_registration(&ctx.registration).await
    } else {
        None
    };
    commits.retain(|commit| !commit.reply.is_closed());
    if commits.is_empty() {
        return;
    }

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
                    drop(commit.take_reserved());
                    let _caller_gone = commit.reply.send(StagedCommitOutcome::Refused);
                }
                return;
            }
        },
        None => None,
    };
    commits.retain(|commit| !commit.reply.is_closed());
    if commits.is_empty() {
        return;
    }

    let mut staged = Vec::with_capacity(commits.len());
    let mut reservations = Vec::with_capacity(commits.len());
    let mut all_events = Vec::new();
    let mut all_records: Vec<EventRecord> = Vec::new();
    let mut refused_tail: Option<oneshot::Sender<StagedCommitOutcome>> = None;

    let mut iter = commits.into_iter();
    while let Some(commit) = iter.next() {
        let reserved = commit.take_reserved();
        if commit.reply.is_closed() {
            drop(reserved);
            continue;
        }
        let planned = match &mut history_lock {
            Some(lock) => match lock.stage_and_plan(commit.facts) {
                Ok(planned) => planned,
                Err(StagingRefused) => {
                    drop(reserved);
                    refused_tail = Some(commit.reply);
                    let remaining: Vec<QueuedCommit> = iter.collect();
                    requeue(remaining);
                    break;
                }
            },
            None => PlannedCommit::unstaged(commit.facts),
        };
        let original_queued_at = reserved.as_ref().map(PendingSaveWork::queued_at);
        if let Some(reserved) = reserved {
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
            original_queued_at,
        });
    }

    // Pure streaming run: no durable save needed, release history and tell live text now (B2).
    if all_events.is_empty() {
        drop(history_lock);
        drop(reservations);
        for entry in staged {
            if !entry.planned.live.is_empty() {
                let steps = entry
                    .planned
                    .live
                    .into_iter()
                    .map(|(_, step)| step)
                    .collect();
                tell_live_text(&ctx.writer, &ctx.session.session_key, steps);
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

    // Submit the coalesced save while `SessionHistory` is held (B4), carrying live text at each
    // causal fact-level event-count boundary so `publish_saved` delivers it atomically (B2, S2).
    if reservations.is_empty() {
        reservations.push(
            ctx.writer
                .reserve_pending_work(ctx.session.session_key.clone()),
        );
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
        .map(|ts| {
            ctx.writer
                .reserve_pending_work_at(ctx.session.session_key.clone(), ts)
        });
    let save = submit_save(ctx, reservations, binding, all_events, live_at_event_count);
    drop(history_lock);

    match save.committed(&ctx.registration).await {
        Ok(committed) => {
            drop(coalesced_hold);
            let mut stored = stored_events(&committed, all_records).into_iter();
            for entry in staged {
                let durable = (entry.event_count > 0)
                    .then(|| stored.by_ref().take(entry.event_count).collect());
                let _ = entry.reply.send(StagedCommitOutcome::Ready {
                    facts: entry.planned.facts,
                    durable,
                });
            }
        }
        Err(BatchNotSaved::Unsaved(reason)) => {
            drop(coalesced_hold);
            let (undos, replies): (Vec<_>, Vec<_>) = staged
                .into_iter()
                .map(|e| (e.planned.undo, e.reply))
                .unzip();
            if let Some(hub) = &hub {
                hub.revert_staged_logs(ctx.registration.session(), undos)
                    .await;
            }
            for reply in replies {
                let _ = reply.send(StagedCommitOutcome::Unsaved(reason.clone()));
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
                            ctx.writer
                                .reserve_pending_work_at(ctx.session.session_key.clone(), queued_at)
                        })
                    })
                    .collect::<Vec<_>>()
            });
            drop(coalesced_hold);
            let undos = staged
                .iter_mut()
                .map(|e| std::mem::take(&mut e.planned.undo))
                .collect();
            if let Some(hub) = &hub {
                hub.revert_staged_logs(ctx.registration.session(), undos)
                    .await;
            }
            if let Some(replay_reservations) = replay_reservations {
                replay_individually(hub.as_ref(), ctx, staged, replay_reservations).await;
            } else {
                let _ = staged
                    .remove(0)
                    .reply
                    .send(StagedCommitOutcome::LogRefused(refusal));
            }
        }
    }

    if let Some(reply) = refused_tail {
        let _ = reply.send(StagedCommitOutcome::Refused);
    }
}

fn submit_save(
    ctx: &StageDriverContext,
    reservations: Vec<PendingSaveWork>,
    binding: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
) -> LastingSave {
    let carries_registration = binding.is_some();
    LastingSave {
        receipt: PendingSaveWork::submit_coalesced_events_with_registration(
            reservations,
            Some(ctx.session.clone()),
            binding,
            events,
            live_at_event_count,
        ),
        carries_registration,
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
    replay_reservations: Vec<Option<PendingSaveWork>>,
) {
    for (entry, replay_reserved) in entries.into_iter().zip(replay_reservations) {
        let binding = resolve_registration(&ctx.registration).await;
        let (mut lock, plan_events, plan_live, plan_undo) = match hub {
            Some(hub) => {
                let Some(mut lock) = hub.lock_replan_history(ctx.registration.session()).await
                else {
                    drop(replay_reserved);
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
            drop(replay_reserved);
            if !plan_live.is_empty() {
                let steps = plan_live.into_iter().map(|(_, step)| step).collect();
                tell_live_text(&ctx.writer, &ctx.session.session_key, steps);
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
        let mut live_at_event_count = Vec::new();
        for (local_offset, step) in plan_live {
            push_live_at(&mut live_at_event_count, local_offset, step);
        }
        let reserved = replay_reserved.unwrap_or_else(|| {
            ctx.writer
                .reserve_pending_work(ctx.session.session_key.clone())
        });
        let save = submit_save(ctx, vec![reserved], binding, events, live_at_event_count);
        drop(lock.take());
        match save.committed(&ctx.registration).await {
            Ok(committed) => {
                let _ = entry.reply.send(StagedCommitOutcome::Ready {
                    facts: entry.planned.facts,
                    durable: Some(stored_events(&committed, records)),
                });
            }
            Err(error) => {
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
