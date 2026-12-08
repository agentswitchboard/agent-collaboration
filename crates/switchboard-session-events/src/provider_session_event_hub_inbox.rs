//! One bounded publication inbox for each hub session.

use super::{HubEvent, ProviderSessionEventHub, SessionHistory};
use crate::session_log_writer::SessionLogDurableCut;
use message_board::SessionRef;
use session_event_model::{
    CapabilityReport, SessionEvent, SessionSettings, SessionState, SkillView, TypedItemFact,
};
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
};
use switchboard_session_log::{SessionLogHistoryId, StoredSessionLogEvent};
use tokio::sync::{Notify, oneshot, watch};
use tokio_util::sync::CancellationToken;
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
    /// A typed item change the owner admitted; the hub gives it its id and place.
    Item(TypedItemFact),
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

struct InboxInner {
    state: Mutex<InboxState>,
    ready: Notify,
    capacity: usize,
    capacity_returned: watch::Sender<()>,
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
        if inboxes
            .get(&session)
            .is_some_and(|existing| existing.state().closed)
        {
            inboxes.remove(&session);
        }
        match inboxes.entry(session.clone()) {
            Entry::Occupied(entry) => (entry.get().clone(), None),
            Entry::Vacant(entry) => {
                let inbox = HubSessionInbox {
                    inner: Arc::new(InboxInner {
                        state: Mutex::default(),
                        ready: Notify::new(),
                        capacity: capacity.get(),
                        capacity_returned: watch::channel(()).0,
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
    fn state(&self) -> MutexGuard<'_, InboxState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
        let was_full = state.pending.len() == self.inner.capacity;
        for entry in state.pending.drain(..) {
            let _reader_gone = entry.reply.send(Err(HubPublicationRefusal::Superseded));
        }
        if was_full {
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
        state
            .pending
            .push_back(PublicationOffer { publication, reply });
        self.inner.ready.notify_one();
        Ok(result)
    }

    /// A publisher may use this edge to rebase ahead of its armed deadline.
    #[must_use]
    pub fn capacity_returned(&self) -> watch::Receiver<()> {
        self.inner.capacity_returned.subscribe()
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

impl SessionHistory {
    fn apply_owner_facts(
        &mut self,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
        observed_at_ms: u64,
    ) -> Result<(), HubPublicationRefusal> {
        // Validate projection against a disposable view, then apply all facts
        // while attach and any other publisher are excluded. A rejected batch
        // cannot expose a valid prefix to existing subscribers.
        let mut projected = Self::new(1);
        projected.state = self.state.clone();
        projected.settings = self.settings.clone();
        projected.pending.clone_from(&self.pending);
        projected.turn_running = self.turn_running;
        projected.next_sequence = self.next_sequence;
        projected.replay_epoch = self.replay_epoch;
        for fact in &facts {
            projected.validate_owner_fact(fact)?;
        }
        for fact in facts {
            match fact {
                HubPublicationFact::Event(event) | HubPublicationFact::ReplayedEvent(event) => {
                    self.commit_owner_event(event)?;
                }
                HubPublicationFact::Item(fact) => self
                    .typed
                    .apply(fact, observed_at_ms)
                    .map_err(|_| HubPublicationRefusal::Projection)?,
                HubPublicationFact::PreviousTurnEnded { turn_id, outcome } => {
                    self.retain_owner_event(SessionEvent::TurnEnded { turn_id, outcome })?;
                }
                HubPublicationFact::Skills(skills) => {
                    self.skill_view.send_replace(skills);
                }
                HubPublicationFact::ReplayBoundary | HubPublicationFact::HistoryUnavailable => {
                    self.reset_owner_history(true)?;
                }
                // Durable events are installed by the inbox against its coverage.
                HubPublicationFact::Durable(_) => {}
            }
        }
        self.inventory_metadata
            .observe_activity_at(observed_at_seconds);
        Ok(())
    }

    fn validate_owner_fact(
        &mut self,
        fact: &HubPublicationFact,
    ) -> Result<(), HubPublicationRefusal> {
        match fact {
            HubPublicationFact::Event(event) | HubPublicationFact::ReplayedEvent(event) => {
                self.project(event)
                    .map_err(|_| HubPublicationRefusal::Projection)?;
                self.advance_owner_sequence()?;
            }
            HubPublicationFact::PreviousTurnEnded { .. } => {
                self.advance_owner_sequence()?;
            }
            HubPublicationFact::ReplayBoundary | HubPublicationFact::HistoryUnavailable => {
                self.reset_owner_history(true)?;
            }
            HubPublicationFact::Skills(_)
            | HubPublicationFact::Item(_)
            | HubPublicationFact::Durable(_) => {}
        }
        Ok(())
    }

    fn advance_owner_sequence(&mut self) -> Result<u64, HubPublicationRefusal> {
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(HubPublicationRefusal::Projection)?;
        Ok(sequence)
    }

    fn commit_owner_event(&mut self, event: SessionEvent) -> Result<(), HubPublicationRefusal> {
        self.project(&event)
            .map_err(|_| HubPublicationRefusal::Projection)?;
        self.retain_owner_event(event)
    }

    fn retain_owner_event(&mut self, event: SessionEvent) -> Result<(), HubPublicationRefusal> {
        let sequence = self.advance_owner_sequence()?;
        let item = HubEvent { sequence, event };
        match &item.event {
            SessionEvent::ItemStarted { item: snapshot }
            | SessionEvent::ItemUpdated { item: snapshot } => {
                self.items
                    .entry(snapshot.item_id.clone())
                    .or_default()
                    .latest = Some(item.clone());
            }
            SessionEvent::ItemCompleted { item_id } => {
                self.items.entry(item_id.clone()).or_default().completion = Some(item.clone());
            }
            _ => {
                self.events.insert(sequence, item.clone());
            }
        }
        let _no_subscribers = self.sender.send(item);
        Ok(())
    }

    pub(super) fn reset_owner_history(
        &mut self,
        replace_history: bool,
    ) -> Result<(), HubPublicationRefusal> {
        let replay_epoch = self
            .replay_epoch
            .checked_add(1)
            .ok_or(HubPublicationRefusal::Projection)?;
        let _no_subscribers = self.sender.send(HubEvent {
            sequence: self.next_sequence,
            event: SessionEvent::ResyncRequired { replay_epoch },
        });
        self.sender = tokio::sync::broadcast::channel(self.subscriber_capacity).0;
        self.replay_epoch = replay_epoch;
        self.skill_view.send_replace(SkillView::Unknown);
        self.pending.clear();
        self.turn_running = false;
        self.state = SessionState::Unloaded;
        self.settings = None;
        self.typed.reset(replay_epoch, replace_history);
        if replace_history {
            self.events.clear();
            self.items.clear();
            self.next_sequence = 1;
        }
        Ok(())
    }

    fn rebase_owner_projection(
        &mut self,
        baseline: HubPublicationBaseline,
        displaced: bool,
    ) -> Result<(), HubPublicationRefusal> {
        let replace_history = displaced || baseline.history == HubHistoryAvailability::Unavailable;
        if !replace_history && self.next_sequence.checked_add(3).is_none() {
            return Err(HubPublicationRefusal::Projection);
        }
        self.reset_owner_history(replace_history)?;
        self.turn_running = baseline.turn_running;
        if let Some(capabilities) = baseline.capabilities {
            self.commit_owner_event(SessionEvent::CapabilitiesChanged { capabilities })?;
        }
        if let Some(settings) = baseline.settings {
            self.commit_owner_event(SessionEvent::SettingsChanged { settings })?;
        }
        self.commit_owner_event(SessionEvent::StateChanged {
            state: baseline.state,
        })?;
        self.skill_view.send_replace(baseline.skills);
        Ok(())
    }
}

#[cfg(test)]
#[path = "provider_session_event_hub_inbox_test.rs"]
mod tests;
