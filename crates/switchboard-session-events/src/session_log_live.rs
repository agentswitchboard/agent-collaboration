//! The writer's live publication (M20, R37, R38, R54): every saved event and every addition to
//! an open part's text, in the one order a reader can join without a gap or a repeat.
//!
//! A saved event is published while the writer still holds the store, straight after its
//! forced commit, so [`SessionLogWriter::capture_head_and_subscribe`] (which holds the store
//! too) sees each event either at or below the head it reads, or on the stream it subscribes.
//! Live text never takes the store: it is ordered against a join by the live state's own lock,
//! under which the join copies every open part's text and subscribes. A part's text carries
//! its revision and byte offset, which the saved head cannot order (D39): the head divides
//! numbered events only.
//!
//! An item's live text is held until the forced group that opened the item has committed, so
//! no reader sees text of an item the log does not yet hold. Text for a finished item, an
//! older revision or the wrong offset is refused.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError, Weak},
};

use super::draft_journal_writer::{DraftJournalWriter, DraftLayoutRollout};
#[path = "live_draft_sync.rs"]
mod live_draft_sync;
use live_draft_sync::{DraftChanges, DraftSyncAction};

use switchboard_session_log::{
    NewSessionLogEvent, PLAIN_JSON_ENCODING, SESSION_LOG_FORMAT_VERSION, SavedSessionLogEvent,
    SessionLogEventPayload, SessionLogEventRecord, SessionLogHistoryId, SessionLogKey,
    SessionLogMemberOutcome, SessionLogStore, SessionLogStoreError, StoredSessionLogEvent,
};
use switchboard_session_payloads::{ItemId, PartId};
use tokio::sync::broadcast;

use super::{SessionLogCommitted, SessionLogReadError, SessionLogWriter, WriterRequest};

/// How many changes one session's live stream holds for its slowest reader before that reader
/// lags and is cut off (R39). The writer never waits for a reader.
const LIVE_STREAM_CAPACITY: usize = 1024;

/// What kind of text an open part carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LivePartKind {
    /// A message's or thinking's text.
    Text,
    /// A running tool's output so far.
    ToolOutput,
}

/// One open part's whole text so far, as a reader joining now is sent it. The text's length
/// is the byte offset from which the stream's additions to this revision continue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenPartText {
    pub item_id: ItemId,
    pub part_id: PartId,
    pub kind: LivePartKind,
    pub part_revision: u32,
    pub text: String,
}

/// Text appended to one revision of an open part, starting at `from_byte`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveTextAddition {
    pub item_id: ItemId,
    pub part_id: PartId,
    pub part_revision: u32,
    pub from_byte: u32,
    pub text: String,
}

/// One change to an open part's live text, owned beside the live publisher to avoid a cycle
/// between `session_log_writer` and `provider_session_event_hub`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LiveTextStep {
    Begin {
        item_id: ItemId,
        part_id: PartId,
        kind: LivePartKind,
        part_revision: u32,
    },
    Append(LiveTextAddition),
}

/// One change on a session's live stream, in the order the writer made it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionLiveChange {
    /// A saved event, at its number, published straight after its forced commit.
    Saved(Box<StoredSessionLogEvent>),
    /// A part's text starts over, empty, at a new revision.
    PartRevision {
        item_id: ItemId,
        part_id: PartId,
        kind: LivePartKind,
        part_revision: u32,
    },
    /// Text added to an open part.
    TextAdded(LiveTextAddition),
    /// The part's item finished or was interrupted; its text goes no further.
    PartClosed { item_id: ItemId, part_id: PartId },
    /// The session's history was replaced; a reader of the old one must start again.
    HistoryReplaced { history_id: SessionLogHistoryId },
}

/// A reader's join: the saved head and every open part's text so far, taken together with the
/// stream of every later change, so the reader misses nothing and sees nothing twice.
pub struct SessionLiveCut {
    pub history_id: SessionLogHistoryId,
    /// The newest saved event at the join. Saved events after it arrive on `changes`.
    pub durable_head: u64,
    /// Even a deferred baseline stops walking at the last place saved by the join.
    pub last_item_place: u64,
    /// Each open part's whole text at the join. Additions after it arrive on `changes`.
    pub open_parts: Vec<OpenPartText>,
    pub changes: broadcast::Receiver<SessionLiveChange>,
}

/// Why live text was not published. Nothing reached a reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LiveTextRefusal {
    #[error("the item already finished")]
    ItemFinished,
    #[error("the part is not open")]
    UnknownPart,
    #[error("the part is already at this revision or a newer one")]
    StaleRevision,
    #[error("the text does not continue at the part's current end")]
    OffsetMismatch,
    #[error("the part's text would exceed the largest byte offset a frame can name")]
    TooLong,
}

struct LivePart {
    kind: LivePartKind,
    revision: u32,
    text: String,
    /// Published to readers; false until the item's opening event has committed (D39).
    visible: bool,
    /// Journal that received the prefix for this revision.
    draft_journal_gen: Option<u64>,
}

/// Only an uncertain commit followed by an unreadable receipt opens this queue.
/// Later commits stay behind it until the original events can be looked up.
struct PendingLiveEvents {
    events: Vec<NewSessionLogEvent>,
    live_steps: Vec<(usize, Vec<LiveTextStep>)>,
}

struct SessionLive {
    pending: VecDeque<Arc<PendingLiveEvents>>,
    history_id: Option<SessionLogHistoryId>,
    sender: broadcast::Sender<SessionLiveChange>,
    opened_items: BTreeSet<ItemId>,
    finished_items: BTreeSet<ItemId>,
    parts: BTreeMap<(ItemId, PartId), LivePart>,
}

impl SessionLive {
    fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            history_id: None,
            sender: broadcast::channel(LIVE_STREAM_CAPACITY).0,
            opened_items: BTreeSet::new(),
            finished_items: BTreeSet::new(),
            parts: BTreeMap::new(),
        }
    }

    fn send(&self, change: SessionLiveChange) {
        let _no_readers = self.sender.send(change);
    }

    /// A new history: every part and item of the old one is gone.
    fn start_history(&mut self, history_id: SessionLogHistoryId) {
        self.history_id = Some(history_id);
        self.opened_items.clear();
        self.finished_items.clear();
        self.parts.clear();
    }

    /// Binds the live state to the session's history. The first binding keeps what was held
    /// before it, such as text told before the first save or join (D39); a history other than
    /// the bound one starts over.
    fn bind_history(&mut self, history_id: &SessionLogHistoryId) {
        match &self.history_id {
            None => self.history_id = Some(history_id.clone()),
            Some(bound) if bound == history_id => {}
            Some(_) => self.start_history(history_id.clone()),
        }
    }

    fn apply_saved(&mut self, event: StoredSessionLogEvent, drafts: &mut DraftChanges<'_>) {
        self.bind_history(&event.history_id);
        let opened = match &event.record.payload {
            SessionLogEventPayload::ItemOpened { item } => Some(item.id.clone()),
            _ => None,
        };
        let finished = match &event.record.payload {
            SessionLogEventPayload::ItemFinished { item }
            | SessionLogEventPayload::ItemInterrupted { item } => Some(item.id.clone()),
            _ => None,
        };
        self.send(SessionLiveChange::Saved(Box::new(event)));
        if let Some(item_id) = opened {
            self.opened_items.insert(item_id.clone());
            self.reveal_held_parts(&item_id, drafts);
        }
        if let Some(item_id) = finished {
            drafts.forget_item(&item_id);
            self.opened_items.remove(&item_id);
            self.finished_items.insert(item_id.clone());
            let closing: Vec<_> = self
                .parts
                .keys()
                .filter(|(item, _)| *item == item_id)
                .cloned()
                .collect();
            for key in closing {
                if let Some(part) = self.parts.remove(&key)
                    && part.visible
                {
                    self.send(SessionLiveChange::PartClosed {
                        item_id: key.0,
                        part_id: key.1,
                    });
                }
            }
        }
    }

    /// The item's opening event has committed: its held parts reach readers now, each as a
    /// new revision followed by the text it holds.
    fn reveal_held_parts(&mut self, item_id: &ItemId, drafts: &mut DraftChanges<'_>) {
        let mut revealed = Vec::new();
        for ((item, part_id), part) in &mut self.parts {
            if item == item_id && !part.visible {
                part.visible = true;
                drafts.sync(self.history_id.as_ref(), item_id, part, None);
                revealed.push((part_id.clone(), part.kind, part.revision, part.text.clone()));
            }
        }
        for (part_id, kind, part_revision, text) in revealed {
            self.send(SessionLiveChange::PartRevision {
                item_id: item_id.clone(),
                part_id: part_id.clone(),
                kind,
                part_revision,
            });
            if !text.is_empty() {
                self.send(SessionLiveChange::TextAdded(LiveTextAddition {
                    item_id: item_id.clone(),
                    part_id,
                    part_revision,
                    from_byte: 0,
                    text,
                }));
            }
        }
    }

    fn begin_part(
        &mut self,
        item_id: &ItemId,
        part_id: &PartId,
        kind: LivePartKind,
        part_revision: u32,
    ) -> Result<(), LiveTextRefusal> {
        if self.finished_items.contains(item_id) {
            return Err(LiveTextRefusal::ItemFinished);
        }
        let key = (item_id.clone(), part_id.clone());
        if self
            .parts
            .get(&key)
            .is_some_and(|part| part.revision >= part_revision)
        {
            return Err(LiveTextRefusal::StaleRevision);
        }
        let visible = self.opened_items.contains(item_id);
        self.parts.insert(
            key,
            LivePart {
                kind,
                revision: part_revision,
                text: String::new(),
                visible,
                draft_journal_gen: None,
            },
        );
        if visible {
            self.send(SessionLiveChange::PartRevision {
                item_id: item_id.clone(),
                part_id: part_id.clone(),
                kind,
                part_revision,
            });
        }
        Ok(())
    }

    fn append_text(
        &mut self,
        addition: LiveTextAddition,
        drafts: &mut DraftChanges<'_>,
    ) -> Result<(), LiveTextRefusal> {
        if self.finished_items.contains(&addition.item_id) {
            return Err(LiveTextRefusal::ItemFinished);
        }
        let part = self
            .parts
            .get_mut(&(addition.item_id.clone(), addition.part_id.clone()))
            .ok_or(LiveTextRefusal::UnknownPart)?;
        if part.revision != addition.part_revision {
            return Err(LiveTextRefusal::StaleRevision);
        }
        if usize::try_from(addition.from_byte).ok() != Some(part.text.len()) {
            return Err(LiveTextRefusal::OffsetMismatch);
        }
        if u32::try_from(part.text.len().saturating_add(addition.text.len())).is_err() {
            return Err(LiveTextRefusal::TooLong);
        }
        let from_byte = part.text.len();
        part.text.push_str(&addition.text);
        let visible = part.visible;
        if visible && !addition.text.is_empty() {
            drafts.sync(
                self.history_id.as_ref(),
                &addition.item_id,
                part,
                Some((&addition, from_byte)),
            );
            self.send(SessionLiveChange::TextAdded(addition));
        }
        Ok(())
    }

    fn apply_live_steps(&mut self, steps: &[LiveTextStep], drafts: &mut DraftChanges<'_>) {
        for step in steps {
            let told = match step {
                LiveTextStep::Begin {
                    item_id,
                    part_id,
                    kind,
                    part_revision,
                } => self.begin_part(item_id, part_id, *kind, *part_revision),
                LiveTextStep::Append(addition) => self.append_text(addition.clone(), drafts),
            };
            if let Err(refusal) = told {
                tracing::warn!(%refusal, "live text of a typed item was not told");
            }
        }
    }

    fn publish_events(
        &mut self,
        events: &[NewSessionLogEvent],
        live_at_event_count: &[(usize, Vec<LiveTextStep>)],
        history_id: &SessionLogHistoryId,
        saved: &[SavedSessionLogEvent],
        drafts: &mut DraftChanges<'_>,
    ) {
        let mut next_live = 0;
        while let Some((at, steps)) = live_at_event_count.get(next_live)
            && *at == 0
        {
            self.apply_live_steps(steps, drafts);
            next_live += 1;
        }
        for (idx, (event, number)) in events.iter().zip(saved).enumerate() {
            self.apply_saved(
                StoredSessionLogEvent {
                    event_id: event.event_id.clone(),
                    history_id: history_id.clone(),
                    event_number: number.event_number,
                    record: SessionLogEventRecord {
                        format_version: SESSION_LOG_FORMAT_VERSION,
                        encoding: PLAIN_JSON_ENCODING.to_owned(),
                        request_id: event.request_id.clone(),
                        payload: event.payload.clone(),
                    },
                },
                drafts,
            );
            let count = idx + 1;
            while let Some((at, steps)) = live_at_event_count.get(next_live)
                && *at == count
            {
                self.apply_live_steps(steps, drafts);
                next_live += 1;
            }
        }
    }

    fn snapshot(&self) -> Vec<OpenPartText> {
        self.parts
            .iter()
            .filter(|(_, part)| part.visible)
            .map(|((item_id, part_id), part)| OpenPartText {
                item_id: item_id.clone(),
                part_id: part_id.clone(),
                kind: part.kind,
                part_revision: part.revision,
                text: part.text.clone(),
            })
            .collect()
    }
}

/// Every session's live state; one lock orders live text against joins.
#[derive(Default)]
pub(crate) struct SessionLogLive {
    // Order changes through dispatch so an earlier note cannot overtake a finish or reset.
    drafts: Mutex<(u64, Weak<DraftJournalWriter>)>,
    sessions: std::sync::Mutex<BTreeMap<SessionLogKey, SessionLive>>,
    /// Test only: whether each join still held the store between its head and its subscribe.
    #[cfg(test)]
    joins_holding_store: std::sync::Mutex<Vec<bool>>,
}

impl SessionLogLive {
    #[cfg(test)]
    fn join_probe(&self, store_held: bool) {
        self.joins_holding_store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(store_held);
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, BTreeMap<SessionLogKey, SessionLive>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn update_with_drafts<T>(
        &self,
        update: impl FnOnce(
            &mut BTreeMap<SessionLogKey, SessionLive>,
            &mut Vec<DraftSyncAction>,
            Option<u64>,
        ) -> T,
    ) -> T {
        let slot = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        let journal = slot.1.upgrade();
        let mut actions = Vec::new();
        let result = update(
            &mut self.sessions(),
            &mut actions,
            journal.as_ref().map(|_| slot.0),
        );
        // The sessions guard is gone before the journal takes its own parts lock.
        if let Some(journal) = journal {
            for action in actions {
                action.dispatch(&journal, self);
            }
        }
        result
    }

    /// Publishes every events member of a forced group that is known saved, in group order.
    /// The caller still holds the store, so no join can fall between the commit and this.
    pub(crate) fn publish_saved(
        &self,
        group: &[WriterRequest],
        outcomes: &[Option<SessionLogMemberOutcome>],
    ) -> BTreeSet<SessionLogKey> {
        self.update_with_drafts(|sessions, actions, current_gen| {
            let mut deferred = BTreeSet::new();
            for (request, outcome) in group.iter().zip(outcomes) {
                let (
                    WriterRequest::Events {
                        session,
                        events,
                        live_at_event_count,
                        ..
                    },
                    Some(SessionLogMemberOutcome::EventsSaved {
                        history_id,
                        events: saved,
                    }),
                ) = (request, outcome)
                else {
                    continue;
                };
                let live = sessions
                    .entry(session.clone())
                    .or_insert_with(SessionLive::new);
                if live.pending.is_empty() {
                    live.publish_events(
                        events,
                        live_at_event_count,
                        history_id,
                        saved,
                        &mut DraftChanges {
                            session,
                            actions,
                            current_gen,
                        },
                    );
                } else {
                    live.pending.push_back(Arc::new(PendingLiveEvents {
                        events: events.clone(),
                        live_steps: live_at_event_count.clone(),
                    }));
                    deferred.insert(session.clone());
                }
            }
            deferred
        })
    }

    pub(super) fn reconcile_events(
        &self,
        request: &WriterRequest,
        lookup: Result<Option<SessionLogCommitted>, SessionLogStoreError>,
    ) -> Option<SessionLogMemberOutcome> {
        match lookup {
            Ok(Some(receipt)) => {
                let outcome = Some(SessionLogMemberOutcome::EventsSaved {
                    history_id: receipt.history_id,
                    events: receipt.events,
                });
                let _pending = self.publish_saved(
                    std::slice::from_ref(request),
                    std::slice::from_ref(&outcome),
                );
                outcome
            }
            Ok(None) => None,
            Err(_) => {
                if let WriterRequest::Events {
                    session,
                    events,
                    live_at_event_count,
                    ..
                } = request
                {
                    self.update_with_drafts(|sessions, _, _| {
                        sessions
                            .entry(session.clone())
                            .or_insert_with(SessionLive::new)
                            .pending
                            .push_back(Arc::new(PendingLiveEvents {
                                events: events.clone(),
                                live_steps: live_at_event_count.clone(),
                            }));
                    });
                }
                None
            }
        }
    }

    /// The writer, retry and join all hold the store while deciding a receipt.
    /// Leave the front in place across the read, including if the read is cancelled.
    pub(super) async fn resolve_pending(
        &self,
        store: &mut SessionLogStore,
        session: &SessionLogKey,
    ) -> Result<(), SessionLogStoreError> {
        loop {
            let first = self
                .sessions()
                .get(session)
                .and_then(|live| live.pending.front().cloned());
            let Some(first) = first else {
                return Ok(());
            };
            let landed = super::find_commit(store, &first.events).await?;
            self.update_with_drafts(|sessions, actions, current_gen| {
                let live = sessions
                    .entry(session.clone())
                    .or_insert_with(SessionLive::new);
                live.pending.pop_front();
                if let Some(receipt) = landed {
                    live.publish_events(
                        &first.events,
                        &first.live_steps,
                        &receipt.history_id,
                        &receipt.events,
                        &mut DraftChanges {
                            session,
                            actions,
                            current_gen,
                        },
                    );
                }
            });
        }
    }

    fn history_replaced(&self, session: &SessionLogKey, history_id: SessionLogHistoryId) {
        self.update_with_drafts(|sessions, actions, current_gen| {
            let live = sessions
                .entry(session.clone())
                .or_insert_with(SessionLive::new);
            live.pending.clear();
            live.start_history(history_id.clone());
            live.send(SessionLiveChange::HistoryReplaced { history_id });
            if current_gen.is_some() {
                actions.push(DraftSyncAction::ForgetSession {
                    session: session.clone(),
                });
            }
        });
    }
}

impl SessionLogWriter {
    /// Feeds live text to one interval journal (R46). The caller keeps it alive and runs it.
    /// Repeated attachments share the first rollout until the last journal handle drops.
    #[must_use]
    pub fn attach_draft_journal(
        self: &Arc<Self>,
        rollout: DraftLayoutRollout,
    ) -> Arc<DraftJournalWriter> {
        let mut slot = self
            .live
            .drafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(journal) = slot.1.upgrade() {
            return journal;
        }
        let journal = Arc::new(DraftJournalWriter::new(Arc::clone(self), rollout));
        *slot = (slot.0.wrapping_add(1), Arc::downgrade(&journal));
        journal
    }

    /// A reader's atomic join (M20): the session's saved head, each open part's text so far,
    /// and a subscription to every later change. `None` when the session has no log.
    pub async fn capture_head_and_subscribe(
        &self,
        session: &SessionLogKey,
    ) -> Result<Option<SessionLiveCut>, SessionLogReadError> {
        self.check_ready()?;
        // Holding the store keeps every commit, and its publication, on one side of the join.
        let mut store = self.store.lock().await;
        self.live.resolve_pending(&mut store, session).await?;
        let Some(head) = store.head(session).await? else {
            return Ok(None);
        };
        #[cfg(test)]
        self.live.join_probe(self.store.try_lock().is_err());
        let mut sessions = self.live.sessions();
        let live = sessions
            .entry(session.clone())
            .or_insert_with(SessionLive::new);
        live.bind_history(&head.history_id);
        let cut = SessionLiveCut {
            history_id: head.history_id,
            durable_head: head.newest_event_number,
            last_item_place: head.last_item_place,
            open_parts: live.snapshot(),
            changes: live.sender.subscribe(),
        };
        drop(sessions);
        drop(store);
        Ok(Some(cut))
    }

    /// Starts a new revision of an open part, empty. Until the item's opening event has
    /// committed the part is held, and reaches readers only then (D39).
    pub fn begin_live_part(
        &self,
        session: &SessionLogKey,
        item_id: &ItemId,
        part_id: &PartId,
        kind: LivePartKind,
        part_revision: u32,
    ) -> Result<(), LiveTextRefusal> {
        let mut sessions = self.live.sessions();
        let live = sessions
            .entry(session.clone())
            .or_insert_with(SessionLive::new);
        live.begin_part(item_id, part_id, kind, part_revision)
    }

    /// Appends `text` to the part's current revision, which must end at `from_byte`.
    pub fn append_live_text(
        &self,
        session: &SessionLogKey,
        addition: LiveTextAddition,
    ) -> Result<(), LiveTextRefusal> {
        self.live
            .update_with_drafts(|sessions, actions, current_gen| {
                let live = sessions
                    .get_mut(session)
                    .ok_or(LiveTextRefusal::UnknownPart)?;
                live.append_text(
                    addition,
                    &mut DraftChanges {
                        session,
                        actions,
                        current_gen,
                    },
                )
            })
    }

    /// Starts a new history for a session whose history the agent replaced, and tells every
    /// reader of the old one to start again.
    pub async fn replace_history(
        &self,
        session: &SessionLogKey,
        start_may_be_missing: bool,
    ) -> Result<SessionLogHistoryId, SessionLogReadError> {
        self.check_ready()?;
        let mut store = self.store.lock().await;
        let history_id = store
            .replace_history(session, start_may_be_missing, self.now_ms())
            .await?;
        self.known_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session.clone(), history_id.clone());
        self.live.history_replaced(session, history_id.clone());
        drop(store);
        Ok(history_id)
    }
}

#[cfg(test)]
#[path = "session_log_live_test.rs"]
mod tests;
