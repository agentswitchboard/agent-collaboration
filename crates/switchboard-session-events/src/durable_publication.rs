//! One owner batch's way from the session owner to readers: forced into the session log first,
//! then offered to the hub, then reconciled until both the owner-stamp order and the durable
//! coverage are proven (R34, R35, R47).
//!
//! The owner allocates every stamp. The durable numbers come from the log. A batch is reported
//! applied only when the inbox has applied its stamp and covers its durable events; a lost
//! receipt or an out-of-sequence refusal is reconciled from the inbox's applied state, without
//! waiting for new traffic, without rewriting SQLite and without showing an event twice.

use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use router_clock::RuntimeClock;
use switchboard_session_log::{
    NewSessionLogEvent, PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogEventRecord,
    SessionLogEventRefusal, SessionLogKey, SessionLogSessionInput, StoredSessionLogEvent,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::{
    RegistrationLookup, SessionLogCommitFailure, SessionLogCommitted, SessionLogWriter,
    owner_inbox::{
        HubPublication, HubPublicationBaseline, HubPublicationFact, HubPublicationReceipt,
        HubPublicationRefusal, HubPublicationStamp, HubSessionInbox, InboxAppliedState,
    },
    registration_lookup::RegistrationForSave,
    session_log_facts::lasting_log_facts,
    session_log_writer::{PendingSaveWork, SessionLogDurableCut},
};

/// How long a publisher waits for room in a full inbox before it reports the batch refused.
const FULL_INBOX_WAIT: Duration = Duration::from_secs(10);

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
    /// The latest save that waits to look up Central's registration before it is submitted;
    /// every later save is submitted after it, so the log receives the owner's order.
    previous_lookup_save: Mutex<Option<oneshot::Receiver<()>>>,
}

type SaveReceipt = Result<
    oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>,
    SessionLogCommitFailure,
>;

/// A batch's lasting facts on their way into the log.
enum LastingSave {
    /// Submitted when the batch was published, with the registration it carries, if any.
    Submitted {
        receipt: SaveReceipt,
        carries_registration: bool,
    },
    /// Waits for the earlier lookup save's submission, looks up Central's registration, then
    /// submits with it, so even a session's first save binds a registration already on disk.
    /// Its work counts toward the session's recording health from publication (`reserved`),
    /// so a slow lookup holds new turns as any waiting save does (R48).
    AfterLookup {
        earlier: Option<oneshot::Receiver<()>>,
        submitted: oneshot::Sender<()>,
        reserved: PendingSaveWork,
        session: SessionLogSessionInput,
        events: Vec<NewSessionLogEvent>,
    },
}

impl LastingSave {
    /// Submits if not yet submitted, then waits for the commit.
    async fn committed(
        self,
        registration: &RegistrationLookup,
    ) -> Result<SessionLogCommitted, BatchNotSaved> {
        let (receipt, carries_registration) = match self {
            Self::Submitted {
                receipt,
                carries_registration,
            } => (receipt, carries_registration),
            Self::AfterLookup {
                earlier,
                submitted,
                reserved,
                session,
                events,
            } => {
                if let Some(earlier) = earlier {
                    let _earlier_submitted = earlier.await;
                }
                let binding = registration.resolve_for_save().await;
                let carries_registration = binding.is_some();
                let receipt =
                    reserved.submit_events_with_registration(Some(session), binding, events);
                let _next = submitted.send(());
                (receipt, carries_registration)
            }
        };
        let receipt = receipt.map_err(|failure| BatchNotSaved::Unsaved(failure.to_string()))?;
        match receipt.await {
            Ok(Ok(committed)) => {
                if carries_registration {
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

struct OfferTurn {
    previous: Option<oneshot::Receiver<()>>,
    done: oneshot::Sender<()>,
}

impl OfferTurn {
    async fn wait(&mut self) {
        if let Some(previous) = self.previous.take() {
            let _previous_dropped = previous.await;
        }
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
            previous_lookup_save: Mutex::default(),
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

    fn take_turn(&self) -> OfferTurn {
        let (done, next) = oneshot::channel();
        let previous = self
            .previous_offer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(next);
        OfferTurn { previous, done }
    }

    /// Starts the save of a batch's lasting facts, carrying Central's registration onto the
    /// header in the same commit while the session is unbound (D43). Once the registration is
    /// bound or found, and no earlier save still waits on a lookup, the save is submitted now;
    /// otherwise it looks the registration up first, submitted after every earlier save.
    fn save_lasting(
        &self,
        writer: &Arc<SessionLogWriter>,
        events: Vec<NewSessionLogEvent>,
    ) -> LastingSave {
        let mut previous = self
            .previous_lookup_save
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // An earlier lookup save that is already submitted (or was dropped) no longer orders
        // anything.
        let earlier = previous.take().and_then(|mut earlier_save| {
            matches!(
                earlier_save.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            )
            .then_some(earlier_save)
        });
        if earlier.is_none()
            && let RegistrationForSave::Ready(registration) = self.registration.for_save_now()
        {
            let carries_registration = registration.is_some();
            return LastingSave::Submitted {
                receipt: writer.submit_events_with_registration(
                    self.session.session_key.clone(),
                    Some(self.session.clone()),
                    registration,
                    events,
                ),
                carries_registration,
            };
        }
        let (submitted, next) = oneshot::channel();
        *previous = Some(next);
        LastingSave::AfterLookup {
            earlier,
            submitted,
            reserved: writer.reserve_pending_work(self.session.session_key.clone()),
            session: self.session.clone(),
            events,
        }
    }

    /// Saves the batch's lasting facts (submitted in the owner's order), then offers the
    /// batch to the inbox and reconciles. The returned future owns everything it needs.
    pub fn publish_commit(
        &self,
        stamp: HubPublicationStamp,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static {
        let mut turn = self.take_turn();
        let log_facts = lasting_log_facts(&facts);
        let save = match &self.writer {
            Some(writer) if !log_facts.is_empty() => {
                let events = log_facts
                    .into_iter()
                    .map(|payload| writer.new_event(payload))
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
                Some((self.save_lasting(writer, events), records))
            }
            Some(_) | None => None,
        };
        let context = self.context();
        let registration = Arc::clone(&self.registration);
        async move {
            let durable = match save {
                None => Ok(None),
                Some((save, records)) => save
                    .committed(&registration)
                    .await
                    .map(|committed| Some(stored_events(&committed, records))),
            };
            turn.wait().await;
            // A batch whose lasting facts were not saved reaches no reader and is never
            // reported applied, whether the log refused them or could not save (R47).
            let durable = match durable {
                Ok(durable) => durable,
                Err(BatchNotSaved::LogRefused(refusal)) => {
                    tracing::warn!(%refusal, "the session log refused an owner batch's facts");
                    let _next = turn.done.send(());
                    return DurablePublicationOutcome::LogRefused(refusal);
                }
                Err(BatchNotSaved::Unsaved(reason)) => {
                    tracing::warn!(%reason, "an owner batch was not saved to the session log");
                    let _next = turn.done.send(());
                    return DurablePublicationOutcome::Refused;
                }
            };
            let durable_end = durable
                .as_ref()
                .and_then(|events| events.last())
                .map(|event| (event.history_id.clone(), event.event_number));
            let mut hub_facts = facts;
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
            let _next = turn.done.send(());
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
    /// restores every confirmed fact.
    pub fn publish_rebase(
        &self,
        stamp: HubPublicationStamp,
        baseline: HubPublicationBaseline,
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static {
        let mut turn = self.take_turn();
        let context = self.context();
        async move {
            turn.wait().await;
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
                    let _next = turn.done.send(());
                    return DurablePublicationOutcome::Refused;
                }
            };
            let offered = context.offer(publication).await;
            let _next = turn.done.send(());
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

struct PublishContext {
    inbox: HubSessionInbox,
    writer: Option<Arc<SessionLogWriter>>,
    session: SessionLogKey,
}

impl PublishContext {
    /// Offers a publication, waiting race-free for room while the inbox is full: the capacity
    /// signal is subscribed before each offer, and the exact publication is offered again.
    /// A hub without the log keeps the in-memory hub's single offer.
    async fn offer(
        &self,
        mut publication: HubPublication,
    ) -> Result<HubPublicationReceipt, HubPublicationRefusal> {
        let Some(writer) = &self.writer else {
            return self.inbox.try_offer(publication);
        };
        let clock: &Arc<dyn RuntimeClock> = writer.clock();
        let deadline = clock.monotonic_now().after(FULL_INBOX_WAIT);
        loop {
            let mut capacity = self.inbox.capacity_returned();
            capacity.mark_unchanged();
            match self.inbox.try_offer_returning(publication) {
                Ok(receipt) => return Ok(receipt),
                Err((HubPublicationRefusal::Full, refused)) => {
                    publication = refused;
                    let waited =
                        router_clock::timeout_at(clock.as_ref(), deadline, capacity.changed())
                            .await;
                    if !matches!(waited, Ok(Ok(()))) {
                        return Err(HubPublicationRefusal::Full);
                    }
                }
                Err((refusal, _)) => return Err(refusal),
            }
        }
    }

    async fn settle_commit(
        &self,
        stamp: HubPublicationStamp,
        durable_end: Option<(switchboard_session_log::SessionLogHistoryId, u64)>,
        offered: Result<HubPublicationReceipt, HubPublicationRefusal>,
    ) -> DurablePublicationOutcome {
        let refusal = match offered {
            Ok(receipt) => match receipt.await {
                Ok(Ok(applied)) if applied == stamp => None,
                Ok(Ok(_)) | Err(_) => Some(HubPublicationRefusal::OutOfSequence),
                Ok(Err(refusal)) => Some(refusal),
            },
            Err(refusal) => Some(refusal),
        };
        if matches!(
            refusal,
            Some(HubPublicationRefusal::Superseded | HubPublicationRefusal::Closed)
        ) {
            return DurablePublicationOutcome::Refused;
        }
        self.reconcile(stamp, durable_end).await
    }

    /// Settles a batch from the inbox's applied state: `Applied` only when the stamp order and
    /// the durable coverage both hold. A missing durable cut is installed stamp-neutrally.
    async fn reconcile(
        &self,
        stamp: HubPublicationStamp,
        durable_end: Option<(switchboard_session_log::SessionLogHistoryId, u64)>,
    ) -> DurablePublicationOutcome {
        let InboxAppliedState::Live {
            last_applied_stamp,
            durable_coverage,
            durable_history,
        } = self.inbox.applied_state(stamp.incarnation)
        else {
            return DurablePublicationOutcome::Refused;
        };
        let durable_covered = durable_end.as_ref().is_none_or(|(history, end)| {
            durable_history.as_ref() == Some(history) && durable_coverage >= Some(*end)
        });
        let stamp_applied = last_applied_stamp >= Some(stamp.sequence);
        if durable_covered && stamp_applied {
            return DurablePublicationOutcome::Applied;
        }
        if !durable_covered {
            self.repair_durable_cut(stamp.incarnation).await;
        }
        if !stamp_applied {
            // The owner's stamp did not apply: an earlier batch is missing. The owner's own
            // rebase restores the projection; reporting this batch applied would cancel it.
            return DurablePublicationOutcome::Refused;
        }
        match self.inbox.applied_state(stamp.incarnation) {
            InboxAppliedState::Live {
                durable_coverage,
                durable_history,
                ..
            } if durable_end.as_ref().is_none_or(|(history, end)| {
                durable_history.as_ref() == Some(history) && durable_coverage >= Some(*end)
            }) =>
            {
                DurablePublicationOutcome::Applied
            }
            _ => DurablePublicationOutcome::Refused,
        }
    }

    /// Installs the committed SQLite cut the inbox is missing, without an owner stamp.
    async fn repair_durable_cut(&self, incarnation: Uuid) {
        let Ok(Some(cut)) = self.missing_cut(incarnation).await else {
            return;
        };
        if let Ok(receipt) = self
            .offer(HubPublication::DurableCutRepair {
                incarnation,
                durable_cut: Box::new(cut),
            })
            .await
        {
            let _applied = receipt.await;
        }
    }

    /// The committed cut after what the inbox already covers in the log's current history.
    async fn missing_cut(&self, incarnation: Uuid) -> Result<Option<SessionLogDurableCut>, ()> {
        let Some(writer) = &self.writer else {
            return Ok(None);
        };
        let Ok(head) = writer.head(&self.session).await else {
            return Err(());
        };
        let Some(head) = head else {
            return Ok(None);
        };
        let after = match self.inbox.applied_state(incarnation) {
            InboxAppliedState::Live {
                durable_coverage,
                durable_history,
                ..
            } if durable_history.as_ref() == Some(&head.history_id) => {
                durable_coverage.unwrap_or(0)
            }
            _ => 0,
        };
        writer
            .durable_cut(&self.session, after)
            .await
            .map_err(|_| ())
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
