//! One bounded publication inbox for each hub session.

use super::{ProviderSessionEventHub, SessionHistory};
use crate::session_log_writer::SessionLogDurableCut;
use message_board::SessionRef;
use session_event_model::{
    CapabilityReport, SessionEvent, SessionSettings, SessionState, SkillView, TypedItemFact,
};

#[path = "provider_session_item_staging.rs"]
mod item_staging;
#[path = "provider_session_owner_facts.rs"]
mod owner_facts;
#[path = "session_log_facts.rs"]
mod session_log_facts;
pub use super::typed_items::{StagedItemChange, StagedItemChanges};
pub(crate) use item_staging::{PlannedCommit, StagingRefused, tell_live_text};
pub use owner_facts::SETTINGS_SYNC_WAIT;
pub(crate) use session_log_facts::lasting_log_fact;
pub use session_log_facts::lasting_log_facts;
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
};
use switchboard_session_log::{SessionLogHistoryId, StoredSessionLogEvent};
use tokio::sync::{Notify, oneshot, watch};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HubPublicationStamp {
    pub incarnation: Uuid,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HubHistoryAvailability {
    Available,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HubPublicationFact {
    Event(SessionEvent),
    /// An event the agent replayed from its own history on load; projected like `Event`, but
    /// never saved to the session log as a new fact (R40 refill owns replays).
    ReplayedEvent(SessionEvent),
    /// A typed item change the owner admitted; the hub gives it its id and place. The
    /// durable publisher saves it to the session log before readers see it (DEL-12).
    Item(TypedItemFact),
    /// A typed item the agent replayed from its own history on load: it updates the typed
    /// view like `Item`, but is never saved to the session log as a new fact (R40).
    ReplayedItem(TypedItemFact),
    /// The typed view's changes the durable publisher staged for one `Item` or
    /// `ReplayedItem` fact before the batch was saved, shown when the batch is applied.
    StagedItems(StagedItemChanges),
    PreviousTurnEnded {
        turn_id: String,
        outcome: session_event_model::TurnOutcome,
    },
    Skills(SkillView),
    ReplayBoundary,
    HistoryUnavailable,
    /// One event of the session log, confirmed by its forced save, at its durable number.
    /// Installed once; an event the inbox already covers is skipped, never shown twice.
    Durable(Box<StoredSessionLogEvent>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubPublicationBaseline {
    pub state: SessionState,
    pub turn_running: bool,
    /// Active turn id when `turn_running` is true, so a replacing rebase keeps new drafts
    /// associated with the running turn (S3).
    pub active_turn_id: Option<String>,
    pub capabilities: Option<CapabilityReport>,
    pub settings: Option<SessionSettings>,
    pub skills: SkillView,
    pub history: HubHistoryAvailability,
}

#[derive(Debug)]
pub enum HubPublication {
    Commit {
        stamp: HubPublicationStamp,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    },
    /// A metadata rebase: it never advances durable coverage and never clears durable events.
    Rebase {
        stamp: HubPublicationStamp,
        baseline: Box<HubPublicationBaseline>,
    },
    /// The owner's rebase, carrying the session log's committed durable cut, so a deadline
    /// rebase restores every confirmed fact rather than dropping it.
    DurableCutRebase {
        stamp: HubPublicationStamp,
        baseline: Box<HubPublicationBaseline>,
        durable_cut: Box<SessionLogDurableCut>,
    },
    /// Installs committed durable events the inbox is missing without consuming an owner
    /// stamp; the inbox's last applied stamp is left as it is. Its receipt names that stamp.
    DurableCutRepair {
        incarnation: Uuid,
        durable_cut: Box<SessionLogDurableCut>,
    },
}

impl HubPublication {
    fn incarnation(&self) -> Uuid {
        match self {
            Self::Commit { stamp, .. }
            | Self::Rebase { stamp, .. }
            | Self::DurableCutRebase { stamp, .. } => stamp.incarnation,
            Self::DurableCutRepair { incarnation, .. } => *incarnation,
        }
    }
}

/// What the inbox has applied for one incarnation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InboxAppliedState {
    Live {
        /// The owner-batch stamp order: the highest owner stamp applied.
        last_applied_stamp: Option<u64>,
        /// The highest durable session-log number installed, in `durable_history`.
        durable_coverage: Option<u64>,
        durable_history: Option<SessionLogHistoryId>,
    },
    Superseded,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HubPublicationRefusal {
    #[error("the session's hub inbox is full")]
    Full,
    #[error("the session's hub inbox is closed")]
    Closed,
    #[error("a different session owner incarnation has the inbox")]
    Superseded,
    #[error("publication must resume from a rebase or the next sequence")]
    OutOfSequence,
    #[error("the hub could not apply the session publication")]
    Projection,
}

pub type HubPublicationReceipt =
    oneshot::Receiver<Result<HubPublicationStamp, HubPublicationRefusal>>;

#[derive(Clone)]
pub struct HubSessionInbox {
    inner: Arc<InboxInner>,
}

// Type erasure keeps the hub independent of durable_publication (F5).
type StageQueueSlot = Arc<Mutex<Option<Arc<dyn std::any::Any + Send + Sync>>>>;

struct InboxInner {
    settlements: TaskTracker,
    saves: Arc<crate::SessionSaves>,
    state: Mutex<InboxState>,
    ready: Notify,
    capacity: usize,
    capacity_returned: watch::Sender<()>,
    /// Saves and rebases keep one order across owner and inbox replacements for this session.
    stage_queue: StageQueueSlot,
    #[cfg(test)]
    apply_gate: Mutex<Option<(oneshot::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    #[cfg(test)]
    contended_offer: Mutex<Option<oneshot::Sender<()>>>,
}

#[derive(Default)]
struct InboxState {
    incarnation: Option<Uuid>,
    last_applied: Option<u64>,
    /// The highest durable session-log number installed in this session's history. Kept apart
    /// from `last_applied`: only a durable install advances it, and no rebase lowers it.
    durable_coverage: Option<u64>,
    durable_history: Option<SessionLogHistoryId>,
    displaced_projection: bool,
    pending: VecDeque<PublicationOffer>,
    closed: bool,
}

struct PublicationOffer {
    _settlement: Option<TaskTrackerToken>,
    publication: HubPublication,
    reply: oneshot::Sender<Result<HubPublicationStamp, HubPublicationRefusal>>,
}

pub struct HubInboxTask {
    session: SessionRef,
    hub: Arc<ProviderSessionEventHub>,
    inbox: HubSessionInbox,
}

impl ProviderSessionEventHub {
    /// The first lookup returns the one worker for this inbox. Its lifetime is
    /// the hub's, even when the session owner that publishes to it is replaced.
    pub fn owner_inbox(
        self: &Arc<Self>,
        session: SessionRef,
        capacity: NonZeroUsize,
    ) -> (HubSessionInbox, Option<HubInboxTask>) {
        use std::collections::btree_map::Entry;

        let mut inboxes = self
            .owner_inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A closed inbox lost its worker; a session reopened on a live hub gets a fresh one,
        // whose owner then restores the committed durable cut.
        let previous = if inboxes
            .get(&session)
            .is_some_and(|existing| existing.state().closed)
        {
            inboxes.remove(&session)
        } else {
            None
        };
        match inboxes.entry(session.clone()) {
            Entry::Occupied(entry) => (entry.get().clone(), None),
            Entry::Vacant(entry) => {
                let stage_queue = previous
                    .as_ref()
                    .map(|inbox| Arc::clone(&inbox.inner.stage_queue))
                    .unwrap_or_default();
                // A closed tracker can still take new tokens. Its waiters
                // wake whenever the last outstanding terminal is delivered.
                let settlements = TaskTracker::new();
                settlements.close();
                let inbox = HubSessionInbox {
                    inner: Arc::new(InboxInner {
                        settlements,
                        saves: previous.map(|inbox| inbox.saves()).unwrap_or_else(|| {
                            crate::SessionSaves::new(
                                self.clock.clone(),
                                session.session_id.as_str().to_owned(),
                            )
                        }),
                        state: Mutex::default(),
                        ready: Notify::new(),
                        capacity: capacity.get(),
                        capacity_returned: watch::channel(()).0,
                        stage_queue,
                        #[cfg(test)]
                        apply_gate: Mutex::default(),
                        #[cfg(test)]
                        contended_offer: Mutex::default(),
                    }),
                };
                entry.insert(inbox.clone());
                let worker = HubInboxTask {
                    session,
                    hub: Arc::clone(self),
                    inbox: inbox.clone(),
                };
                (inbox, Some(worker))
            }
        }
    }
}

impl HubSessionInbox {
    pub(crate) fn track_settlement(
        &self,
        facts: &[HubPublicationFact],
    ) -> Option<TaskTrackerToken> {
        facts
            .iter()
            .any(|fact| {
                matches!(
                    fact,
                    HubPublicationFact::Event(
                        SessionEvent::TurnEnded { .. } | SessionEvent::InteractionResolved { .. }
                    ) | HubPublicationFact::PreviousTurnEnded { .. }
                )
            })
            .then(|| self.inner.settlements.token())
    }

    pub(super) async fn wait_for_settlements(&self) {
        self.inner.settlements.wait().await;
    }

    pub(crate) fn saves(&self) -> Arc<crate::SessionSaves> {
        self.inner.saves.clone()
    }

    fn state(&self) -> MutexGuard<'_, InboxState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether `incarnation` is still the live owner installed on this inbox (F5).
    #[must_use]
    pub fn is_incarnation_current(&self, incarnation: Uuid) -> bool {
        let state = self.state();
        !state.closed && state.incarnation == Some(incarnation)
    }

    /// Losing the reader worker does not retire the owner that submits saves.
    pub(crate) fn accepts_save_from(
        &self,
        incarnation: Uuid,
        session: &SessionRef,
        hub: Option<&ProviderSessionEventHub>,
    ) -> bool {
        let state = self.state();
        if state.incarnation != Some(incarnation) {
            return false;
        }
        if !state.closed {
            return true;
        }
        // Reopening can install another owner on a fresh inbox. Release the old
        // state first to keep the registry-before-inbox lock order of owner_inbox.
        drop(state);
        let Some(hub) = hub else {
            return true;
        };
        hub.owner_inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session)
            .and_then(|current| current.state().incarnation)
            .is_none_or(|installed| installed == incarnation)
    }

    /// Returns the per-session staging queue shared by every publisher bound to this inbox (F5).
    pub(crate) fn stage_queue_or_init<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut slot = self
            .inner
            .stage_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = slot
            .as_ref()
            .and_then(|any| Arc::clone(any).downcast::<T>().ok())
        {
            return existing;
        }
        let created = Arc::new(T::default());
        *slot = Some(Arc::clone(&created) as Arc<dyn std::any::Any + Send + Sync>);
        created
    }

    /// The registry advances the inbox only for the incarnation it replaces.
    /// Displaced offers are answered without touching the history lock.
    pub fn install_incarnation(
        &self,
        expected: Option<Uuid>,
        new: Uuid,
    ) -> Result<(), HubPublicationRefusal> {
        let mut state = self.state();
        if state.closed {
            return Err(HubPublicationRefusal::Closed);
        }
        if state.incarnation != expected {
            return Err(HubPublicationRefusal::Superseded);
        }
        if expected == Some(new) {
            return Ok(());
        }
        state.incarnation = Some(new);
        state.last_applied = None;
        state.displaced_projection = expected.is_some();
        for entry in state.pending.drain(..) {
            let _reader_gone = entry.reply.send(Err(HubPublicationRefusal::Superseded));
        }
        if expected.is_some() {
            self.inner.capacity_returned.send_replace(());
        }
        Ok(())
    }

    pub fn try_offer(
        &self,
        publication: HubPublication,
    ) -> Result<HubPublicationReceipt, HubPublicationRefusal> {
        self.try_offer_returning(publication)
            .map_err(|(refusal, _publication)| refusal)
    }

    /// Like [`Self::try_offer`], but a refused publication comes back unchanged, so a
    /// publisher waiting on a full inbox can offer exactly the same batch again.
    pub fn try_offer_returning(
        &self,
        publication: HubPublication,
    ) -> Result<HubPublicationReceipt, (HubPublicationRefusal, HubPublication)> {
        let mut state = match self.inner.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => {
                #[cfg(test)]
                if let Some(entered) = self
                    .inner
                    .contended_offer
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let _receiver_gone = entered.send(());
                }
                // The worker applies under this lock without awaiting. Its short
                // critical section keeps the apply and incarnation fence ordered.
                self.state()
            }
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        if state.closed {
            return Err((HubPublicationRefusal::Closed, publication));
        }
        if state.incarnation != Some(publication.incarnation()) {
            return Err((HubPublicationRefusal::Superseded, publication));
        }
        if state.pending.len() == self.inner.capacity {
            return Err((HubPublicationRefusal::Full, publication));
        }
        let (reply, result) = oneshot::channel();
        // Take over before the publisher releases its place. Applying or
        // discarding the offer releases this token, independent of the reader.
        let settlement = match &publication {
            HubPublication::Commit { facts, .. } => self.track_settlement(facts),
            _ => None,
        };
        state.pending.push_back(PublicationOffer {
            _settlement: settlement,
            publication,
            reply,
        });
        self.inner.ready.notify_one();
        Ok(result)
    }

    /// Wakes a publisher when capacity returns, the worker closes or the owner changes.
    #[must_use]
    pub fn capacity_returned(&self) -> watch::Receiver<()> {
        self.inner.capacity_returned.subscribe()
    }

    /// Subscribe before checking state so closure cannot be missed between the two.
    pub(crate) async fn closed(&self) {
        let mut changes = self.capacity_returned();
        while !self.state().closed {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// Atomically verifies `incarnation` is still current on this inbox and invokes `run` with
    /// `displaced_projection` while holding the inbox state lock (G4). Uses the same lock order
    /// as `HubInboxTask::apply_one` (`SessionHistory` first, then inbox `state`).
    pub(crate) fn with_current_incarnation_displacement<R>(
        &self,
        incarnation: Uuid,
        run: impl FnOnce(bool) -> R,
    ) -> Option<R> {
        let state = self.state();
        if state.closed || state.incarnation != Some(incarnation) {
            return None;
        }
        Some(run(state.displaced_projection))
    }

    /// What this inbox has applied for `incarnation`: the owner-stamp order and, separately,
    /// the durable coverage. A publisher reconciles a lost or refused receipt from this,
    /// without waiting for new traffic.
    #[must_use]
    pub fn applied_state(&self, incarnation: Uuid) -> InboxAppliedState {
        let state = self.state();
        if state.closed {
            InboxAppliedState::Closed
        } else if state.incarnation != Some(incarnation) {
            InboxAppliedState::Superseded
        } else {
            InboxAppliedState::Live {
                last_applied_stamp: state.last_applied,
                durable_coverage: state.durable_coverage,
                durable_history: state.durable_history.clone(),
            }
        }
    }
}

impl HubInboxTask {
    pub async fn run(self, shutdown: CancellationToken) {
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.inbox.inner.ready.notified() => {
                    let history = {
                        let mut all = self.hub.histories.lock().await;
                        all.entry(self.session.clone()).or_insert_with(|| Arc::new(
                            tokio::sync::Mutex::new(SessionHistory::new(self.hub.subscriber_capacity)),
                        )).clone()
                    };
                    let mut history = tokio::select! {
                        () = shutdown.cancelled() => return,
                        history = history.lock() => history,
                    };
                    self.apply_one(&mut history);
                }
            }
        }
    }

    fn apply_one(&self, history: &mut SessionHistory) {
        // Holding this lock while mutating history fences a rebase from a
        // replacement against an old batch already waiting for history.
        let mut state = self.inbox.state();
        let Some(entry) = state.pending.pop_front() else {
            return;
        };
        #[cfg(test)]
        if let Some((entered, release)) = self
            .inbox
            .inner
            .apply_gate
            .lock()
            .expect("apply probe")
            .take()
        {
            let _receiver_gone = entered.send(());
            let _test_stopped = release.recv();
        }
        // Typed items are first seen when the hub applies them, on its injected clock.
        let observed_at_ms =
            u64::try_from(self.hub.clock.utc_now().timestamp_millis()).unwrap_or(0);
        let result = apply_publication(history, &mut state, entry.publication, observed_at_ms);
        self.hub.tell_title_change(&self.session, history);
        self.hub.tell_usage(&self.session, history);
        let _reader_gone = entry.reply.send(result);
        self.inbox.inner.capacity_returned.send_replace(());
        if !state.pending.is_empty() {
            self.inbox.inner.ready.notify_one();
        }
    }
}

impl Drop for HubInboxTask {
    fn drop(&mut self) {
        let mut state = self.inbox.state();
        state.closed = true;
        for entry in state.pending.drain(..) {
            let _reader_gone = entry.reply.send(Err(HubPublicationRefusal::Closed));
        }
        drop(state);
        // Publishers waiting for room have no receipt to wake them on closure.
        self.inbox.inner.capacity_returned.send_replace(());
    }
}

fn apply_publication(
    history: &mut SessionHistory,
    state: &mut InboxState,
    publication: HubPublication,
    observed_at_ms: u64,
) -> Result<HubPublicationStamp, HubPublicationRefusal> {
    let prior = state.last_applied;
    let next = prior.and_then(|sequence| sequence.checked_add(1));
    let stamp = match publication {
        HubPublication::Commit {
            stamp,
            facts,
            observed_at_seconds,
        } if next == Some(stamp.sequence) => {
            let (owner_facts, durable): (Vec<_>, Vec<_>) = facts
                .into_iter()
                .partition(|fact| !matches!(fact, HubPublicationFact::Durable(_)));
            history.apply_owner_facts(owner_facts, observed_at_seconds, observed_at_ms)?;
            install_durable_events(
                history,
                state,
                durable.into_iter().filter_map(|fact| match fact {
                    HubPublicationFact::Durable(event) => Some(*event),
                    _ => None,
                }),
            );
            stamp
        }
        HubPublication::Rebase { stamp, baseline } if stamp.sequence > prior.unwrap_or(0) => {
            history.rebase_owner_projection(*baseline, state.displaced_projection)?;
            state.displaced_projection = false;
            stamp
        }
        HubPublication::DurableCutRebase {
            stamp,
            baseline,
            durable_cut,
        } if stamp.sequence > prior.unwrap_or(0) => {
            check_durable_cut(state, &durable_cut)?;
            history.rebase_owner_projection(*baseline, state.displaced_projection)?;
            state.displaced_projection = false;
            install_durable_events(history, state, durable_cut.events);
            stamp
        }
        HubPublication::DurableCutRepair {
            incarnation,
            durable_cut,
        } => {
            check_durable_cut(state, &durable_cut)?;
            install_durable_events(history, state, durable_cut.events);
            // Stamp-neutral: the receipt names the owner stamp the inbox still stands at.
            return Ok(HubPublicationStamp {
                incarnation,
                sequence: prior.unwrap_or(0),
            });
        }
        _ => return Err(HubPublicationRefusal::OutOfSequence),
    };
    state.last_applied = Some(stamp.sequence);
    Ok(stamp)
}

/// A committed durable cut must reach back to what the inbox covers in the same log history,
/// or start that history from its first event. Installing it skips events already covered, so
/// nothing is shown twice, and coverage only moves forward.
fn check_durable_cut(
    state: &InboxState,
    cut: &SessionLogDurableCut,
) -> Result<(), HubPublicationRefusal> {
    let covered = if state.durable_history.as_ref() == Some(&cut.history_id) {
        state.durable_coverage.unwrap_or(0)
    } else {
        0
    };
    if cut.events_after > covered {
        // The cut would leave a hole between the coverage and its first event.
        return Err(HubPublicationRefusal::Projection);
    }
    Ok(())
}

fn install_durable_events(
    history: &mut SessionHistory,
    state: &mut InboxState,
    events: impl IntoIterator<Item = StoredSessionLogEvent>,
) {
    for event in events {
        if state.durable_history.as_ref() != Some(&event.history_id) {
            if event.event_number != 1 {
                // A later event of an unseen history cannot be installed without its start.
                break;
            }
            state.durable_history = Some(event.history_id.clone());
            state.durable_coverage = None;
            history.durable_events.clear();
        }
        let covered = state.durable_coverage.unwrap_or(0);
        if event.event_number <= covered {
            continue;
        }
        if event.event_number != covered.saturating_add(1) {
            break;
        }
        state.durable_coverage = Some(event.event_number);
        history.durable_events.insert(event.event_number, event);
    }
}
#[cfg(test)]
#[path = "provider_session_event_hub_inbox_test.rs"]
mod tests;
