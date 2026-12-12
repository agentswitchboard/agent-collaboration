//! One owner batch's way from the session owner to readers: staged against the session's typed
//! view, forced into the session log, then offered to the hub, then reconciled until both the
//! owner-stamp order and the durable coverage are proven (R34, R35, R47, DEL-12).
//!
//! The owner allocates every stamp. The typed view gives every item its id and place when the
//! batch is staged, and the log saves exactly those items. The durable numbers come from the
//! log. A batch is reported applied only when the inbox has applied its stamp and covers its
//! durable events; a lost receipt or an out-of-sequence refusal is reconciled from the inbox's
//! applied state, without waiting for new traffic, without rewriting SQLite and without
//! showing an event twice.

use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
};

use switchboard_session_log::{
    NewSessionLogEvent, PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogEventRecord,
    SessionLogEventRefusal, SessionLogKey, SessionLogSessionInput, SessionRegistrationBinding,
    StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use crate::{
    RegistrationLookup, SessionLogCommitFailure, SessionLogCommitted, SessionLogWriter,
    owner_inbox::{
        HubPublication, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
        HubSessionInbox, StagedCommit, tell_live_text,
    },
    registration_lookup::RegistrationForSave,
    session_log_writer::PendingSaveWork,
};

#[path = "durable_publication_context.rs"]
mod publish_context;
use publish_context::PublishContext;

/// What the owner is told about one batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DurablePublicationOutcome {
    /// The inbox applied the batch's stamp and covers every durable event it saved.
    Applied,
    /// The batch did not reach readers as a whole. Its durable events, if saved, are installed
    /// stamp-neutrally where the inbox can take them; the owner's rebase restores the rest.
    Refused,
    /// The log's own rules refused the batch's lasting facts (such as the end of a turn the
    /// log never saw open), so nothing of it was saved and nothing of it reached readers
    /// (R47). The owner's rebase restores its projection from what the log holds.
    LogRefused(SessionLogEventRefusal),
}

/// Why a batch's save did not give it durable events to publish.
enum BatchNotSaved {
    /// The log refused the facts by its own rules; nothing was saved.
    LogRefused(SessionLogEventRefusal),
    /// The log could not save; nothing was confirmed.
    Unsaved(String),
}

/// Publishes one session owner incarnation's batches through the log to its hub inbox.
pub struct DurablePublisher {
    inbox: HubSessionInbox,
    /// `None` only for a hub composed without the log (tests of the in-memory hub).
    writer: Option<Arc<SessionLogWriter>>,
    session: SessionLogSessionInput,
    registration: Arc<RegistrationLookup>,
    /// The previous batch's offer; each batch offers only after it, so the inbox sees the
    /// owner's order even though each save finishes on its own task.
    previous_offer: Mutex<Option<oneshot::Receiver<()>>>,
    /// The previous batch's staging and save submission; each batch is staged against the
    /// typed view and submitted to the log only after it, so both see the owner's order.
    previous_stage: Mutex<Option<oneshot::Receiver<()>>>,
}

type SaveReceipt = Result<
    oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>,
    SessionLogCommitFailure,
>;

/// A batch's lasting events, submitted to the log in the owner's order.
struct LastingSave {
    receipt: SaveReceipt,
    carries_registration: bool,
}

impl LastingSave {
    /// Waits for the commit.
    async fn committed(
        self,
        registration: &RegistrationLookup,
    ) -> Result<SessionLogCommitted, BatchNotSaved> {
        let receipt = self
            .receipt
            .map_err(|failure| BatchNotSaved::Unsaved(failure.to_string()))?;
        match receipt.await {
            Ok(Ok(committed)) => {
                if self.carries_registration {
                    registration.bound_by_save();
                }
                Ok(committed)
            }
            Ok(Err(SessionLogCommitFailure::Refused(refusal))) => {
                Err(BatchNotSaved::LogRefused(refusal))
            }
            Ok(Err(failure)) => Err(BatchNotSaved::Unsaved(failure.to_string())),
            Err(_) => Err(BatchNotSaved::Unsaved(
                "the session log's writer stopped".to_owned(),
            )),
        }
    }
}

/// A hub session as the session log first meets it: its key, its agent and the agent's id.
#[must_use]
pub fn session_log_input(session: &message_board::SessionRef) -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: session_log_key(session),
        agent_kind: Some(session.endpoint.endpoint_id.as_str().to_owned()),
        agent_session_id: Some(session.session_id.as_str().to_owned()),
    }
}

/// The session log's key for a hub session: its endpoint and the agent's session id.
#[must_use]
pub fn session_log_key(session: &message_board::SessionRef) -> SessionLogKey {
    SessionLogKey::for_hub_session(
        session.endpoint.service_id.as_str(),
        session.endpoint.endpoint_id.as_str(),
        session.session_id.as_str(),
    )
}

/// The hub session a session log key names, the reverse of [`session_log_key`]; `None` for a
/// key no hub session made.
#[must_use]
pub fn hub_session_for_log_key(key: &SessionLogKey) -> Option<message_board::SessionRef> {
    let (service_id, endpoint_id, session_id) = key.hub_session()?;
    Some(message_board::SessionRef {
        endpoint: message_board::SessionEndpointRef {
            service_id: message_board::ServiceId::try_from(service_id.to_owned()).ok()?,
            endpoint_id: message_board::EndpointId::try_from(endpoint_id.to_owned()).ok()?,
        },
        session_id: message_board::SessionId::try_from(session_id.to_owned()).ok()?,
    })
}

/// One batch's place in an owner-ordered chain: it waits for the batch before it, and lets
/// the next one go when it is done or dropped.
struct OrderedTurn {
    previous: Option<oneshot::Receiver<()>>,
    done: oneshot::Sender<()>,
}

impl OrderedTurn {
    fn take(chain: &Mutex<Option<oneshot::Receiver<()>>>) -> Self {
        let (done, next) = oneshot::channel();
        let previous = chain
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(next);
        Self { previous, done }
    }

    async fn wait(&mut self) {
        if let Some(previous) = self.previous.take() {
            let _previous_dropped = previous.await;
        }
    }

    fn finish(self) {
        let _next = self.done.send(());
    }
}

impl DurablePublisher {
    #[must_use]
    pub fn new(
        inbox: HubSessionInbox,
        writer: Option<Arc<SessionLogWriter>>,
        session: SessionLogSessionInput,
        registration: RegistrationLookup,
    ) -> Self {
        Self {
            inbox,
            writer,
            session,
            registration: Arc::new(registration),
            previous_offer: Mutex::default(),
            previous_stage: Mutex::default(),
        }
    }

    /// The publisher a session owner incarnation offers its batches through: forced into the
    /// hub's session log first, then applied to `inbox`.
    #[must_use]
    pub fn for_hub_session(
        hub: &Arc<crate::ProviderSessionEventHub>,
        session: &message_board::SessionRef,
        inbox: HubSessionInbox,
    ) -> Self {
        Self::new(
            inbox,
            hub.session_log().cloned(),
            session_log_input(session),
            RegistrationLookup::new(Arc::downgrade(hub), session.clone()),
        )
    }

    fn context(&self) -> PublishContext {
        PublishContext {
            inbox: self.inbox.clone(),
            writer: self.writer.clone(),
            session: self.session.session_key.clone(),
        }
    }

    #[must_use]
    pub fn session_key(&self) -> &SessionLogKey {
        &self.session.session_key
    }

    /// Whether this session may start a new turn now, as its recording health decides (R48,
    /// D41). A hub composed without the log records nothing, so nothing holds its turns.
    #[must_use]
    pub fn admit_new_turn(&self) -> crate::NewTurnAdmission {
        self.writer
            .as_ref()
            .map_or(crate::NewTurnAdmission::Admitted, |writer| {
                writer.admit_new_turn(&self.session.session_key)
            })
    }

    /// Stages the batch against the typed view, saves its lasting facts (submitted in the
    /// owner's order), then offers the batch to the inbox and reconciles. The returned future
    /// owns everything it needs.
    pub fn publish_commit(
        &self,
        stamp: HubPublicationStamp,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static {
        let mut turn = OrderedTurn::take(&self.previous_offer);
        // Only a publisher with the log stages, and only a batch with something to stage or
        // save: without the log the inbox places the batch's items when it applies them, and
        // any other batch goes straight to its offer, as it always did.
        let mut stage = (self.writer.is_some() && needs_staging(&facts))
            .then(|| OrderedTurn::take(&self.previous_stage));
        // A batch that may save counts toward its session's recording health from its
        // publication, through its staging and any registration lookup (R48).
        let reserved = self
            .writer
            .as_ref()
            .filter(|_| may_save(&facts))
            .map(|writer| writer.reserve_pending_work(self.session.session_key.clone()));
        let context = self.context();
        let session = self.session.clone();
        let registration = Arc::clone(&self.registration);
        async move {
            if let Some(stage) = &mut stage {
                stage.wait().await;
            }
            // Resolve any uncached Central registration before taking `SessionHistory` so the
            // history lock stays held continuously from staging through save submission (B4).
            let resolved_binding = if context.writer.is_some() && may_save(&facts) {
                match registration.for_save_now() {
                    RegistrationForSave::Ready(binding) => binding,
                    RegistrationForSave::NeedsLookup => registration.resolve_for_save().await,
                }
            } else {
                None
            };
            let hub = registration.hub().filter(|_| stage.is_some());
            let staged = match (&hub, &context.writer) {
                (Some(hub), Some(writer)) => {
                    hub.stage_owner_commit(
                        registration.session(),
                        facts,
                        writer,
                        &session.session_key,
                        publish_context::FULL_INBOX_WAIT,
                    )
                    .await
                }
                _ => Ok(StagedCommit::unstaged(facts)),
            };
            let Ok(mut staged) = staged else {
                if let Some(stage) = stage.take() {
                    stage.finish();
                }
                turn.wait().await;
                turn.finish();
                return DurablePublicationOutcome::Refused;
            };
            let save = match &context.writer {
                Some(writer) if !staged.events.is_empty() => {
                    let events = std::mem::take(&mut staged.events)
                        .into_iter()
                        .map(|(payload, context)| NewSessionLogEvent {
                            context,
                            ..writer.new_event(payload)
                        })
                        .collect::<Vec<_>>();
                    let records = events
                        .iter()
                        .map(|event| {
                            (
                                event.event_id.clone(),
                                event.request_id.clone(),
                                event.payload.clone(),
                            )
                        })
                        .collect::<Vec<_>>();
                    let reserved = reserved.unwrap_or_else(|| {
                        writer.reserve_pending_work(session.session_key.clone())
                    });
                    let save = submit_lasting(reserved, &session, resolved_binding, events);
                    Some((save, records))
                }
                Some(_) | None => {
                    drop(reserved);
                    None
                }
            };
            staged.release_history();
            let durable = match save {
                None => {
                    // Pure streaming updates have no durable save to wait on (B2): tell live
                    // text now and release the staging turn immediately (B1).
                    if let Some(writer) = &context.writer
                        && !staged.live.is_empty()
                    {
                        tell_live_text(
                            writer,
                            &session.session_key,
                            std::mem::take(&mut staged.live),
                        );
                    }
                    if let Some(stage) = stage.take() {
                        stage.finish();
                    }
                    Ok(None)
                }
                Some((save, records)) => {
                    // Keep `stage` held across the commit (and any rollback) so no later batch
                    // plans against an unconfirmed save (B1), and tell live text only once the
                    // save commits so refused batches leak zero bytes into `SessionLogLive` (B2).
                    let committed = save
                        .committed(&registration)
                        .await
                        .map(|committed| Some(stored_events(&committed, records)));
                    if committed.is_ok() {
                        if let Some(writer) = &context.writer
                            && !staged.live.is_empty()
                        {
                            tell_live_text(
                                writer,
                                &session.session_key,
                                std::mem::take(&mut staged.live),
                            );
                        }
                        if let Some(stage) = stage.take() {
                            stage.finish();
                        }
                    }
                    committed
                }
            };
            // A batch whose lasting facts were not saved reaches no reader and is never
            // reported applied, whether the log refused them or could not save (R47).
            let refused = match durable {
                Ok(durable) => Ok(durable),
                Err(BatchNotSaved::LogRefused(refusal)) => {
                    tracing::warn!(%refusal, "the session log refused an owner batch's facts");
                    Err(DurablePublicationOutcome::LogRefused(refusal))
                }
                Err(BatchNotSaved::Unsaved(reason)) => {
                    tracing::warn!(%reason, "an owner batch was not saved to the session log");
                    Err(DurablePublicationOutcome::Refused)
                }
            };
            let durable = match refused {
                Ok(durable) => durable,
                Err(outcome) => {
                    drop(staged.live);
                    if let Some(hub) = &hub {
                        hub.revert_staged_log(registration.session(), staged.undo)
                            .await;
                    }
                    if let Some(stage) = stage.take() {
                        stage.finish();
                    }
                    turn.wait().await;
                    turn.finish();
                    return outcome;
                }
            };
            turn.wait().await;
            let durable_end = durable
                .as_ref()
                .and_then(|events| events.last())
                .map(|event| (event.history_id.clone(), event.event_number));
            let mut hub_facts = staged.facts;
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
            // The fallback for a session Central registered after its first save: its lookup
            // and header write run only after the batch has reached its readers and released
            // the next batch, so a batch that saves nothing (a settings change before any turn)
            // never waits on them. It also finds the registration the next save carries, and
            // does nothing once a save has bound the header.
            if let Some(writer) = &context.writer {
                registration.bind_once(writer, &context.session).await;
            }
            outcome
        }
    }

    /// Offers the owner's rebase with the log's committed durable cut, so a deadline rebase
    /// restores every confirmed fact. The typed view's allocator starts again in the owner's
    /// order, as the rebase will show it.
    pub fn publish_rebase(
        &self,
        stamp: HubPublicationStamp,
        baseline: HubPublicationBaseline,
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static {
        let mut turn = OrderedTurn::take(&self.previous_offer);
        let mut stage = OrderedTurn::take(&self.previous_stage);
        let context = self.context();
        let registration = Arc::clone(&self.registration);
        async move {
            stage.wait().await;
            let staged = match (registration.hub(), &context.writer) {
                (Some(hub), Some(writer)) => {
                    hub.stage_owner_rebase(
                        registration.session(),
                        &context.inbox,
                        &baseline,
                        writer,
                        publish_context::FULL_INBOX_WAIT,
                    )
                    .await
                }
                _ => Ok(()),
            };
            stage.finish();
            turn.wait().await;
            if staged.is_err() {
                turn.finish();
                return DurablePublicationOutcome::Refused;
            }
            let publication = match context.missing_cut(stamp.incarnation).await {
                Ok(Some(cut)) => HubPublication::DurableCutRebase {
                    stamp,
                    baseline: Box::new(baseline),
                    durable_cut: Box::new(cut),
                },
                // The session has no log yet: there is no durable fact to restore.
                Ok(None) => HubPublication::Rebase {
                    stamp,
                    baseline: Box::new(baseline),
                },
                Err(()) => {
                    turn.finish();
                    return DurablePublicationOutcome::Refused;
                }
            };
            let offered = context.offer(publication).await;
            turn.finish();
            match offered {
                Ok(receipt) => match receipt.await {
                    Ok(Ok(applied)) if applied == stamp => DurablePublicationOutcome::Applied,
                    _ => DurablePublicationOutcome::Refused,
                },
                Err(_) => DurablePublicationOutcome::Refused,
            }
        }
    }
}

/// Whether a batch must be staged against the typed view in the owner's order: it changes the
/// view's items, its turn or its numbering, or it saves lasting facts.
fn needs_staging(facts: &[HubPublicationFact]) -> bool {
    facts.iter().any(|fact| match fact {
        HubPublicationFact::Item(_)
        | HubPublicationFact::ReplayedItem(_)
        | HubPublicationFact::ReplayBoundary
        | HubPublicationFact::HistoryUnavailable => true,
        HubPublicationFact::Event(event) | HubPublicationFact::ReplayedEvent(event) => matches!(
            event,
            session_event_model::SessionEvent::TurnStarted { .. }
                | session_event_model::SessionEvent::TurnEnded { .. }
        ),
        HubPublicationFact::PreviousTurnEnded { .. } => true,
        HubPublicationFact::Skills(_)
        | HubPublicationFact::StagedItems(_)
        | HubPublicationFact::Durable(_) => false,
    })
}

/// Whether a batch may save lasting facts: a turn's start or end, or an agent item.
fn may_save(facts: &[HubPublicationFact]) -> bool {
    facts.iter().any(|fact| {
        matches!(fact, HubPublicationFact::Item(_))
            || crate::owner_inbox::lasting_log_fact(fact).is_some()
    })
}

/// Submits a batch's lasting events synchronously while `SessionHistory` is still held,
/// carrying any Central registration already resolved before staging (D43, B4).
fn submit_lasting(
    reserved: PendingSaveWork,
    session: &SessionLogSessionInput,
    binding: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
) -> LastingSave {
    let carries_registration = binding.is_some();
    LastingSave {
        receipt: reserved.submit_events_with_registration(Some(session.clone()), binding, events),
        carries_registration,
    }
}

fn stored_events(
    committed: &SessionLogCommitted,
    records: Vec<(
        switchboard_session_log::SessionLogEventId,
        String,
        switchboard_session_log::SessionLogEventPayload,
    )>,
) -> Vec<StoredSessionLogEvent> {
    committed
        .events
        .iter()
        .zip(records)
        .map(
            |(saved, (event_id, request_id, payload))| StoredSessionLogEvent {
                event_id,
                history_id: committed.history_id.clone(),
                event_number: saved.event_number,
                record: SessionLogEventRecord {
                    format_version: SESSION_LOG_FORMAT_VERSION,
                    encoding: PLAIN_JSON_ENCODING.to_owned(),
                    request_id,
                    payload,
                },
            },
        )
        .collect()
}

#[cfg(test)]
#[path = "durable_publication_test.rs"]
mod tests;
