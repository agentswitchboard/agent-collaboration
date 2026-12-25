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
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use switchboard_session_log::{
    PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogEventRecord, SessionLogEventRefusal,
    SessionLogKey, SessionLogSessionInput, StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use crate::{
    RegistrationLookup, SessionLogCommitFailure, SessionLogCommitted, SessionLogWriter,
    owner_inbox::{
        HubPublication, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
        HubSessionInbox,
    },
};

#[path = "durable_publication_context.rs"]
mod publish_context;
use publish_context::PublishContext;

#[path = "durable_publication_staging_queue.rs"]
mod staging_queue;
use staging_queue::{QueuedCommitInput, StageQueue};

/// What the owner is told about one batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DurablePublicationOutcome {
    /// The inbox applied the batch's stamp and covers every durable event it saved.
    Applied,
    /// The batch did not reach readers as a whole. Its records were saved, or it had none.
    Refused,
    /// Staging or writing failed before the log confirmed this batch's lasting facts.
    NotSaved,
    /// The log's own rules refused the batch's lasting facts (such as the end of a turn the
    /// log never saw open), so nothing of it was saved and nothing of it reached readers
    /// (R47). The owner's rebase restores its projection from what the log holds.
    LogRefused(SessionLogEventRefusal),
}

/// A stop can arrive while an already saved batch is still waiting for readers.
/// Only the staging and commit code can change whether the batch still needs a save.
#[derive(Clone, Default)]
pub struct PublicationSave(Option<Arc<AtomicBool>>);

impl PublicationSave {
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|pending| pending.load(Ordering::Acquire))
    }

    fn set_pending(&self, pending: bool) {
        if let Some(state) = &self.0 {
            state.store(pending, Ordering::Release);
        }
    }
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
    /// Single-flight coalesced staging and save queue: at most one save is in flight per
    /// session (`B1`), while waiting normal commits coalesce into one SQLite save.
    stage_queue: Arc<StageQueue>,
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
pub(super) struct OrderedTurn {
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

    pub(super) async fn wait(&mut self) {
        if let Some(previous) = self.previous.take() {
            let _previous_dropped = previous.await;
        }
    }

    pub(super) fn finish(self) {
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
        let stage_queue = inbox.stage_queue_or_init::<StageQueue>();
        Self {
            inbox,
            writer,
            session,
            registration: Arc::new(registration),
            previous_offer: Mutex::default(),
            stage_queue,
        }
    }

    #[cfg(test)]
    pub(crate) fn arm_after_plan_pause_for_test(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        self.stage_queue.arm_after_plan_pause()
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
            save: PublicationSave::default(),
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
    /// owner's order, coalescing waiting normal commits into one SQLite save), then offers the
    /// batch to the inbox and reconciles. Once submitted, the detached queue driver owns both the
    /// save and the ordered hub offer (S1, F1, F4, F5).
    pub fn publish_commit(
        &self,
        stamp: HubPublicationStamp,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static {
        self.publish_tracked_commit(stamp, facts, observed_at_seconds)
            .1
    }

    /// Exposes the save separately from completion of the hub offer.
    pub fn publish_tracked_commit(
        &self,
        stamp: HubPublicationStamp,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    ) -> (
        PublicationSave,
        impl Future<Output = DurablePublicationOutcome> + Send + 'static,
    ) {
        let turn = OrderedTurn::take(&self.previous_offer);
        let mut context = self.context();
        let registration = Arc::clone(&self.registration);
        let stage_queue = Arc::clone(&self.stage_queue);
        // Only a publisher with the log stages, and only a batch with something to stage or
        // save: without the log the inbox places the batch's items when it applies them, and
        // any other batch goes straight to its offer, as it always did.
        let dispatch = if let Some(writer) = self.writer.as_ref().filter(|_| needs_staging(&facts))
        {
            // A batch that may save counts toward its session's recording health from its
            // publication, through its staging and any registration lookup (R48).
            let reserved = may_save(&facts)
                .then(|| writer.reserve_pending_work(self.session.session_key.clone()));
            if reserved.is_some() {
                context.save = PublicationSave(Some(Arc::new(AtomicBool::new(true))));
            }
            let ticket = self.stage_queue.enqueue_commit(QueuedCommitInput {
                stamp,
                observed_at_seconds,
                facts,
                reserved,
                turn,
                context: context.clone(),
                session: self.session.clone(),
                writer: Arc::clone(writer),
                registration: Arc::clone(&registration),
            });
            Ok(ticket)
        } else {
            Err((turn, facts))
        };
        let save = context.save.clone();
        let publication = async move {
            let outcome = match dispatch {
                Ok(ticket) => stage_queue
                    .drive_until_answered(ticket)
                    .await
                    .unwrap_or(DurablePublicationOutcome::Refused),
                Err((mut turn, facts)) => {
                    turn.wait().await;
                    let publication = HubPublication::Commit {
                        stamp,
                        facts,
                        observed_at_seconds,
                    };
                    let offered = context.offer(publication).await;
                    turn.finish();
                    let outcome = context.settle_commit(stamp, None, offered).await;
                    if let Some(writer) = &context.writer {
                        registration.bind_once(writer, &context.session).await;
                    }
                    outcome
                }
            };
            match outcome {
                DurablePublicationOutcome::Refused if context.save.is_pending() => {
                    DurablePublicationOutcome::NotSaved
                }
                other => other,
            }
        };
        (save, publication)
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
        let rebase_rx = self.writer.as_ref().map(|writer| {
            self.stage_queue.enqueue_rebase(
                stamp.incarnation,
                self.inbox.clone(),
                baseline.clone(),
                Arc::clone(writer),
                Arc::clone(&self.registration),
            )
        });
        let stage_queue = Arc::clone(&self.stage_queue);
        let context = self.context();
        async move {
            let staged = match rebase_rx {
                Some(rx) => match stage_queue.drive_until_answered(rx).await {
                    Some(result) => result,
                    None => Err(crate::owner_inbox::StagingRefused),
                },
                None => Ok(()),
            };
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
