//! Detached post-save hub offers (`F1`), single-commit `LogRefused` raw-fact replay (`F2`),
//! and session-log save submission helpers for [`super::drive_commit_run`].

use std::sync::Arc;

use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventId, SessionLogEventPayload, SessionLogSessionInput,
    SessionRegistrationBinding, StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use super::super::super::{
    BatchNotSaved, DurablePublicationOutcome, LastingSave, OrderedTurn, stored_events,
};
use super::StagedEntry;
use crate::{
    ProviderSessionEventHub, RegistrationLookup, SessionLogWriter,
    owner_inbox::{
        HubPublication, HubPublicationFact, PlannedCommit, StagingRefused, tell_live_text,
    },
    registration_lookup::RegistrationForSave,
    session_log_writer::{LiveTextStep, PendingSaveWork},
};

pub(super) type EventRecord = (SessionLogEventId, String, SessionLogEventPayload);

pub(super) fn push_live_at(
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

pub(super) async fn resolve_registration(
    registration: &RegistrationLookup,
) -> Option<SessionRegistrationBinding> {
    match registration.for_save_now() {
        RegistrationForSave::Ready(binding) => binding,
        RegistrationForSave::NeedsLookup => registration.resolve_for_save().await,
    }
}

/// Runs the ordered hub offer, reconciliation, and registration fallback on a detached task so
/// cancelling a caller after submission still advances the inbox stamp for later siblings (`F1`).
pub(super) fn spawn_commit_offer(
    entry: StagedEntry,
    mut hub_facts: Vec<HubPublicationFact>,
    durable: Option<Vec<StoredSessionLogEvent>>,
) {
    // A pure stream needs no write. Every other offer follows a confirmed commit.
    entry.context.save.set_pending(false);
    let StagedEntry {
        mut turn,
        context,
        registration,
        stamp,
        observed_at_seconds,
        reply,
        ..
    } = entry;
    tokio::spawn(async move {
        turn.wait().await;
        let durable_end = durable
            .as_ref()
            .and_then(|events| events.last())
            .map(|event| (event.history_id.clone(), event.event_number));
        hub_facts.extend(
            durable
                .into_iter()
                .flatten()
                .map(|event| HubPublicationFact::Durable(Box::new(event))),
        );
        let publication = HubPublication::Commit {
            stamp,
            facts: hub_facts,
            observed_at_seconds,
        };
        let offered = context.offer(publication).await;
        turn.finish();
        let outcome = context.settle_commit(stamp, durable_end, offered).await;
        if let Some(writer) = &context.writer {
            registration.bind_once(writer, &context.session).await;
        }
        let _ = reply.send(outcome);
    });
}

/// Completes a failed/refused/superseded commit without offering it to the inbox, preserving the
/// out-of-sequence refusal rule while releasing `OrderedTurn` in owner order (`F1`).
pub(super) fn spawn_failed_outcome(
    mut turn: OrderedTurn,
    reply: oneshot::Sender<DurablePublicationOutcome>,
    outcome: DurablePublicationOutcome,
) {
    tokio::spawn(async move {
        turn.wait().await;
        turn.finish();
        let _ = reply.send(outcome);
    });
}

pub(super) fn submit_save(
    session: &SessionLogSessionInput,
    reservations: Vec<PendingSaveWork>,
    binding: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
) -> LastingSave {
    let carries_registration = binding.is_some();
    LastingSave {
        receipt: PendingSaveWork::submit_coalesced_events_with_registration(
            reservations,
            Some(session.clone()),
            binding,
            events,
            live_at_event_count,
        ),
        carries_registration,
    }
}

pub(super) fn append_events_and_records(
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

/// Replays each commit from a refused coalesced run individually from its raw facts (`F2`),
/// fencing superseded incarnations (`F5`) and preserving R48 original publication age.
pub(super) async fn replay_individually(
    hub: Option<&Arc<ProviderSessionEventHub>>,
    entries: Vec<StagedEntry>,
    replay_reservations: Vec<Option<PendingSaveWork>>,
) {
    for (mut entry, replay_reserved) in entries.into_iter().zip(replay_reservations) {
        if !entry
            .context
            .inbox
            .is_incarnation_current(entry.stamp.incarnation)
        {
            drop(replay_reserved);
            spawn_failed_outcome(entry.turn, entry.reply, DurablePublicationOutcome::Refused);
            continue;
        }
        let binding = resolve_registration(&entry.registration).await;
        let (mut lock, planned) = match hub {
            Some(hub) => {
                let Some(mut lock) = hub.lock_replan_history(entry.registration.session()).await
                else {
                    drop(replay_reserved);
                    spawn_failed_outcome(
                        entry.turn,
                        entry.reply,
                        DurablePublicationOutcome::Refused,
                    );
                    continue;
                };
                if !entry
                    .context
                    .inbox
                    .is_incarnation_current(entry.stamp.incarnation)
                {
                    drop(lock);
                    drop(replay_reserved);
                    spawn_failed_outcome(
                        entry.turn,
                        entry.reply,
                        DurablePublicationOutcome::Refused,
                    );
                    continue;
                }
                match lock.stage_and_plan(std::mem::take(&mut entry.raw_facts)) {
                    Ok(planned) => (Some(lock), planned),
                    Err(StagingRefused) => {
                        drop(lock);
                        drop(replay_reserved);
                        spawn_failed_outcome(
                            entry.turn,
                            entry.reply,
                            DurablePublicationOutcome::Refused,
                        );
                        continue;
                    }
                }
            }
            None => (
                None,
                PlannedCommit::unstaged(std::mem::take(&mut entry.raw_facts)),
            ),
        };
        entry.context.save.set_pending(!planned.events.is_empty());
        if planned.events.is_empty() {
            drop(lock);
            drop(replay_reserved);
            if !planned.live.is_empty() {
                let steps = planned.live.into_iter().map(|(_, step)| step).collect();
                tell_live_text(&entry.writer, &entry.session.session_key, steps);
            }
            spawn_commit_offer(entry, planned.facts, None);
            continue;
        }
        let mut events = Vec::with_capacity(planned.events.len());
        let mut records = Vec::with_capacity(planned.events.len());
        append_events_and_records(&entry.writer, planned.events, &mut events, &mut records);
        let mut live_at_event_count = Vec::new();
        for (local_offset, step) in planned.live {
            push_live_at(&mut live_at_event_count, local_offset, step);
        }
        let reserved = replay_reserved.unwrap_or_else(|| {
            entry
                .writer
                .reserve_pending_work(entry.session.session_key.clone())
        });
        let save = submit_save(
            &entry.session,
            vec![reserved],
            binding,
            events,
            live_at_event_count,
        );
        drop(lock.take());
        match save.committed(&entry.registration).await {
            Ok(committed) => {
                spawn_commit_offer(
                    entry,
                    planned.facts,
                    Some(stored_events(&committed, records)),
                );
            }
            Err(error) => {
                if let Some(hub) = hub {
                    hub.revert_staged_commits(entry.registration.session(), vec![planned.undo])
                        .await;
                }
                let outcome = match error {
                    BatchNotSaved::LogRefused(refusal) => {
                        tracing::warn!(%refusal, "the session log refused an owner batch's facts");
                        DurablePublicationOutcome::LogRefused(refusal)
                    }
                    BatchNotSaved::Unsaved(reason) => {
                        tracing::warn!(%reason, "an owner batch was not saved to the session log");
                        DurablePublicationOutcome::Refused
                    }
                };
                spawn_failed_outcome(entry.turn, entry.reply, outcome);
            }
        }
    }
}
