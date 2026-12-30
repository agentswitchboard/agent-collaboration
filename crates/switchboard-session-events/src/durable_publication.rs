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
    PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SessionLogEventRecord, SessionLogKey,
    SessionLogSessionInput, StoredSessionLogEvent,
};
use tokio::sync::oneshot;

use crate::{
    RegistrationLookup, SessionLogCommitted, SessionLogWriter,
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
    Shown,
    NotShown,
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
    pending_settlement: Option<tokio_util::task::task_tracker::TaskTrackerToken>,
}

impl OrderedTurn {
    fn take(chain: &Mutex<Option<oneshot::Receiver<()>>>) -> Self {
        let (done, next) = oneshot::channel();
        let previous = chain
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(next);
        Self {
            previous,
            done,
            pending_settlement: None,
        }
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

    #[cfg(feature = "test-support")]
    pub fn after_plan_for_test(&self, hook: impl FnOnce() + Send + 'static) {
        *self
            .stage_queue
            .after_plan_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    #[cfg(feature = "test-support")]
    pub fn after_submit_for_test(&self, hook: impl FnOnce() + Send + 'static) {
        *self
            .stage_queue
            .after_submit_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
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
    pub fn saves(&self) -> Arc<crate::SessionSaves> {
        self.inbox.saves()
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

    /// Why this session's recording is behind; `None` while it keeps up, or without a log.
    #[must_use]
    pub fn recording_behind(&self) -> Option<crate::RecordingBehind> {
        self.writer
            .as_ref()?
            .recording_behind(&self.session.session_key)
    }

    /// Ends when this session's recording keeps up, at once without a log.
    pub fn until_recording_current(&self) -> impl Future<Output = ()> + Send + 'static {
        let recording = self
            .writer
            .clone()
            .map(|writer| (writer, self.session.session_key.clone()));
        async move {
            if let Some((writer, session)) = recording {
                writer.until_recording_current(&session).await;
            }
        }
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
    ) -> impl Future<Output = DurablePublicationOutcome> + Send + 'static + use<> {
        // The queue owns the offer even if its caller goes away. Reserve
        // before the owner can answer Close and hold until inbox handoff.
        let mut turn = OrderedTurn::take(&self.previous_offer);
        turn.pending_settlement = self.inbox.track_settlement(&facts);
        let context = self.context();
        let registration = Arc::clone(&self.registration);
        // Only a publisher with the log stages, and only a batch with something to stage or
        // save: without the log the inbox places the batch's items when it applies them, and
        // any other batch goes straight to its offer, as it always did.
        let dispatch = if let Some(writer) = self.writer.as_ref().filter(|_| needs_staging(&facts))
        {
            // A batch that may save counts toward its session's recording health from its
            // publication, through its staging and any registration lookup (R48).
            let reserved = may_save(&facts)
                .then(|| writer.reserve_pending_work(self.session.session_key.clone()));
            let save = reserved.as_ref().map(|_| {
                self.saves().take(
                    facts
                        .iter()
                        .any(|fact| crate::owner_inbox::lasting_log_fact(fact).is_some()),
                )
            });
            let current = self.inbox.accepts_save_from(
                stamp.incarnation,
                registration.session(),
                registration.hub().as_deref(),
            );
            let ticket = self.stage_queue.enqueue_commit(QueuedCommitInput {
                save,
                current,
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
        async move {
            match dispatch {
                Ok(ticket) => ticket.await.unwrap_or(DurablePublicationOutcome::NotShown),
                Err((mut turn, facts)) => {
                    turn.wait().await;
                    if let Some(hub) = registration.hub() {
                        hub.tell_turn_facts(registration.session(), &facts, None);
                    }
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
            }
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
        let rebase_rx = self.writer.as_ref().map(|writer| {
            self.stage_queue.enqueue_rebase(
                stamp.incarnation,
                self.inbox.clone(),
                baseline.clone(),
                Arc::clone(writer),
                Arc::clone(&self.registration),
            )
        });
        let context = self.context();
        async move {
            let staged = match rebase_rx {
                Some(rx) => match rx.await.ok() {
                    Some(result) => result,
                    None => Err(crate::owner_inbox::StagingRefused),
                },
                None => Ok(()),
            };
            turn.wait().await;
            if staged.is_err() {
                turn.finish();
                return DurablePublicationOutcome::NotShown;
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
                    return DurablePublicationOutcome::NotShown;
                }
            };
            let offered = context.offer(publication).await;
            turn.finish();
            match offered {
                Ok(receipt) => match receipt.await {
                    Ok(Ok(applied)) if applied == stamp => DurablePublicationOutcome::Shown,
                    _ => DurablePublicationOutcome::NotShown,
                },
                Err(_) => DurablePublicationOutcome::NotShown,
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
        | HubPublicationFact::PartialReplayBoundary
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
    let mut replay_boundary = false;
    let mut replay_content = false;
    for fact in facts {
        match fact {
            HubPublicationFact::Item(_) => return true,
            HubPublicationFact::ReplayBoundary => replay_boundary = true,
            HubPublicationFact::ReplayedItem(_) | HubPublicationFact::ReplayedEvent(_) => {
                replay_content = true;
            }
            _ if crate::owner_inbox::lasting_log_fact(fact).is_some() => return true,
            _ => {}
        }
    }
    replay_boundary && replay_content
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

#[cfg(test)]
#[path = "durable_refill_test.rs"]
mod refill_tests;
