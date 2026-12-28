//! Offer confirmed records to readers in order and settle the corresponding save.
use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventId, SessionLogEventPayload, SessionRegistrationBinding,
    StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use super::super::super::{DurablePublicationOutcome, OrderedTurn};
use super::QueuedCommit;
use crate::{
    RegistrationLookup, SessionLogWriter,
    owner_inbox::{HubPublication, HubPublicationFact},
    registration_lookup::RegistrationForSave,
    session_log_writer::LiveTextStep,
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
    entry: QueuedCommit,
    mut hub_facts: Vec<HubPublicationFact>,
    durable: Option<Vec<StoredSessionLogEvent>>,
) {
    let reply = entry.reply;
    let super::QueuedCommitInput {
        mut turn,
        context,
        registration,
        stamp,
        observed_at_seconds,
        save,
        ..
    } = entry.input;
    tokio::spawn(async move {
        turn.wait().await;
        if let Some(hub) = registration.hub() {
            hub.tell_turn_facts(registration.session(), &hub_facts, durable.as_deref());
        }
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
        if let Some(save) = save {
            context.inbox.saves().update(|book| match outcome {
                DurablePublicationOutcome::Shown => book.shown(save.key),
                DurablePublicationOutcome::NotShown => book.not_shown(save.key),
            });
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
