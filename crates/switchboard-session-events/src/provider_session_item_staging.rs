//! An owner batch staged against the session's typed view before its save (DEL-12, R47).
//!
//! The typed view is the one owner of item ids and places. Each owner batch is staged against
//! it in the owner's order, while the durable publisher holds the session's history: its items
//! are given their ids, places and groups, and the session log's events and live text for them
//! are planned from exactly those items. The staged changes ride the batch to the inbox and are
//! shown only when the inbox applies the saved batch. The history stays held until the batch's
//! save is submitted, so the Router's own user message can never be placed between an item's
//! staging and the save that opens it.

use std::sync::Arc;

use message_board::SessionRef;
use switchboard_session_log::{SessionLogEventContext, SessionLogEventPayload, SessionLogKey};
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

use super::super::typed_items::{ItemLogStep, ItemLogUndo, TypedAllocatorUndo};
use super::super::{ProviderSessionEventHub, SessionHistory};
use super::{
    HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubSessionInbox,
    StagedItemChange, StagedItemChanges, session_log_facts::lasting_log_fact,
};
use crate::{SessionLogWriter, session_log_writer::LiveTextStep};

/// Paired rollback records for one staged batch: session-log adapter and typed allocator (F2, F4).
pub(crate) type StagedCommitUndo = (ItemLogUndo, TypedAllocatorUndo);

/// One owner batch staged against the typed view and planned against `log_record`.
pub(crate) struct PlannedCommit {
    pub(crate) replay: Vec<switchboard_session_payloads::Item>,
    pub(crate) facts: Vec<HubPublicationFact>,
    pub(crate) events: Vec<(SessionLogEventPayload, SessionLogEventContext)>,
    pub(crate) live: Vec<(usize, LiveTextStep)>,
    pub(crate) undo: StagedCommitUndo,
}

impl PlannedCommit {
    pub(crate) fn correlate_turn_inputs(&mut self) {
        let starts: std::collections::HashMap<_, _> = self
            .facts
            .iter()
            .filter_map(|fact| match fact {
                HubPublicationFact::Event(session_event_model::SessionEvent::TurnStarted {
                    turn_id,
                    input_id,
                }) => Some((turn_id.as_str(), input_id.as_str())),
                _ => None,
            })
            .collect();
        for (event, context) in &mut self.events {
            if let SessionLogEventPayload::TurnStarted { turn_id } = event {
                context.agent_turn_id = starts
                    .get(turn_id.as_str())
                    .map(|input| (*input).to_owned());
            }
        }
    }
    /// A batch with nothing to stage against (no hub): only its lasting turn facts are saved.
    pub(crate) fn unstaged(facts: Vec<HubPublicationFact>) -> Self {
        let events = facts
            .iter()
            .filter_map(lasting_log_fact)
            .map(|payload| (payload, SessionLogEventContext::default()))
            .collect();
        Self {
            replay: Vec::new(),
            facts,
            events,
            live: Vec::new(),
            undo: (ItemLogUndo::default(), TypedAllocatorUndo::default()),
        }
    }
}

/// Held `SessionHistory` guard for staging a single or coalesced commit run.
pub(crate) struct StagedSessionLock {
    history: OwnedMutexGuard<SessionHistory>,
    observed_at_ms: u64,
}

impl StagedSessionLock {
    /// Stages `facts` against the typed view (recording allocator undo) and plans the resulting
    /// session-log events and live text against `log_record`. If staging fails partway, reverts
    /// the partial allocator mutations immediately before returning `Err(StagingRefused)`.
    pub(crate) fn stage_and_plan(
        &mut self,
        facts: Vec<HubPublicationFact>,
    ) -> Result<PlannedCommit, StagingRefused> {
        self.history.typed.begin_staging();
        let staged = stage_facts(&mut self.history, facts, self.observed_at_ms);
        let allocator_undo = self.history.typed.end_staging();
        let (facts, steps, replay) = match staged {
            Ok(staged) => staged,
            Err(err) => {
                self.history.typed.revert_allocator(allocator_undo);
                return Err(err);
            }
        };
        let record = &mut self.history.typed.log_record;
        let mut plan = record.plan_batch(steps);
        record.defer_tool_refreshes(&mut plan.undo);
        Ok(PlannedCommit {
            replay,
            facts,
            events: plan.events,
            live: plan.live,
            undo: (plan.undo, allocator_undo),
        })
    }
}

/// The allocator needs another place lookup or could not place a typed item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StagingRefused;

impl crate::session_log_writer::ToolWaitSource for Mutex<SessionHistory> {
    fn history_replaced(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.lock().await.typed.log_record.replace_history();
        })
    }

    fn submit_wait<'a>(
        &'a self,
        writer: &'a SessionLogWriter,
        session: switchboard_session_log::SessionLogSessionInput,
        wait: switchboard_session_log::NewSessionLogEvent,
    ) -> crate::session_log_writer::WaitSubmission<'a> {
        Box::pin(async move {
            let (receipt, fallback) = {
                let mut history = self.lock().await;
                let mut events = Vec::new();
                let fallback = history
                    .typed
                    .log_record
                    .approval_description(&wait.payload)
                    .map(|(payload, context, undo)| {
                        let mut refresh = writer.new_event(payload);
                        refresh.context = context;
                        events.push(refresh);
                        (undo, session.clone(), wait.clone())
                    });
                events.push(wait);
                (
                    writer.submit_events(session.session_key.clone(), Some(session), events),
                    fallback,
                )
            };
            let result = match receipt {
                Ok(receiver) => receiver
                    .await
                    .unwrap_or(Err(crate::SessionLogCommitFailure::WriterStopped)),
                Err(error) => Err(error),
            };
            if let (Err(error), Some((undo, session, wait))) = (&result, fallback) {
                self.lock().await.typed.log_record.undo_approval(undo);
                // Only a refused savepoint guarantees neither event landed.
                // Preserve the wait's identity and leave uncertainty to the writer.
                if matches!(error, crate::SessionLogCommitFailure::Refused(_)) {
                    return writer
                        .commit_events(session.session_key.clone(), Some(session), vec![wait])
                        .await
                        .map(|_| ());
                }
            }
            result.map(|_| ())
        })
    }
}

impl ProviderSessionEventHub {
    async fn owned_history(&self, session: &SessionRef) -> OwnedMutexGuard<SessionHistory> {
        let history = self
            .histories
            .lock()
            .await
            .entry(session.clone())
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone();
        history.lock_owned().await
    }

    /// A failed place lookup leaves the allocator untouched. The driver retries after releasing the lock.
    pub(crate) async fn lock_staging_history(
        &self,
        session: &SessionRef,
        writer: &Arc<SessionLogWriter>,
        key: &SessionLogKey,
    ) -> Result<StagedSessionLock, StagingRefused> {
        let mut history = self.owned_history(session).await;
        writer.register_tool_waits(key, OwnedMutexGuard::mutex(&history).clone());
        if history.typed.needs_place_floor() {
            let next_place = writer.next_item_place(key).await.map_err(|error| {
                tracing::warn!(
                    %error,
                    "could not read session log's next item place; waiting to stage the batch"
                );
                StagingRefused
            })?;
            history
                .typed
                .seed_place_floor(next_place.unwrap_or(switchboard_session_log::FIRST_ITEM_PLACE));
        }
        let observed_at_ms = u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0);
        Ok(StagedSessionLock {
            history,
            observed_at_ms,
        })
    }

    /// Stages an owner rebase: the allocator starts again as the inbox will reset what readers
    /// are shown when it applies the rebase. Verifies `incarnation` and reads displacement
    /// atomically under the inbox lock after acquiring `SessionHistory` (G4). Refused when the
    /// incarnation was superseded.
    pub(crate) async fn stage_owner_rebase(
        &self,
        session: &SessionRef,
        incarnation: Uuid,
        inbox: &HubSessionInbox,
        baseline: &HubPublicationBaseline,
    ) -> Result<(), StagingRefused> {
        let mut history = self.owned_history(session).await;
        inbox
            .with_current_incarnation_displacement(incarnation, |displaced| {
                let replace_items =
                    displaced || baseline.history == HubHistoryAvailability::Unavailable;
                history.typed.begin_staging();
                history.typed.reset_allocator(
                    replace_items,
                    baseline.active_turn_id.as_deref(),
                    baseline.turn_running,
                );
                let _ = history.typed.end_staging();
            })
            .ok_or(StagingRefused)
    }

    /// Takes back what one or more staged batches noted in both `log_record` and `TypedItemView`,
    /// in reverse order (F2).
    pub(crate) async fn revert_staged_commits(
        &self,
        session: &SessionRef,
        undos: Vec<StagedCommitUndo>,
    ) {
        let history = self.histories.lock().await.get(session).cloned();
        if let Some(history) = history {
            let mut history = history.lock().await;
            for (log_undo, allocator_undo) in undos.into_iter().rev() {
                history.typed.log_record.revert(log_undo);
                history.typed.revert_allocator(allocator_undo);
            }
        }
    }
}

type StagedFacts = (
    Vec<HubPublicationFact>,
    Vec<ItemLogStep>,
    Vec<switchboard_session_payloads::Item>,
);

/// Each fact in order: typed items staged, turn boundaries observed, lasting facts noted.
fn stage_facts(
    history: &mut SessionHistory,
    facts: Vec<HubPublicationFact>,
    observed_at_ms: u64,
) -> Result<StagedFacts, StagingRefused> {
    let complete = matches!(facts.first(), Some(HubPublicationFact::ReplayBoundary));
    let mut replay = std::collections::BTreeMap::new();
    let mut staged_facts = Vec::with_capacity(facts.len());
    let mut steps = Vec::new();
    for fact in facts {
        if let Some(payload) = lasting_log_fact(&fact) {
            steps.push(ItemLogStep::Lasting(payload));
        }
        match fact {
            HubPublicationFact::Item(item) => {
                let staged = stage_item(history, item, observed_at_ms)?;
                steps.extend(staged.iter().cloned().map(ItemLogStep::Change));
                staged_facts.push(HubPublicationFact::StagedItems(StagedItemChanges {
                    changes: staged,
                }));
            }
            // Keep the latest body at each allocated place in this complete load.
            HubPublicationFact::ReplayedItem(item) => {
                let staged = stage_item(history, item, observed_at_ms)?;
                if complete {
                    for step in &staged {
                        if let crate::TypedItemChange::Placed(item)
                        | crate::TypedItemChange::Updated(item) = &step.change
                        {
                            replay.insert(item.order.get(), item.clone());
                        }
                    }
                }
                staged_facts.push(HubPublicationFact::StagedItems(StagedItemChanges {
                    changes: staged,
                }));
            }
            HubPublicationFact::Event(event) => {
                history.typed.observe_event(&event);
                staged_facts.push(HubPublicationFact::Event(event));
            }
            HubPublicationFact::ReplayedEvent(event) => {
                history.typed.observe_event(&event);
                staged_facts.push(HubPublicationFact::ReplayedEvent(event));
            }
            HubPublicationFact::ReplayBoundary
            | HubPublicationFact::PartialReplayBoundary
            | HubPublicationFact::HistoryUnavailable => {
                steps.extend(history.typed.reset_allocator_impl(true, None, false));
                staged_facts.push(fact);
            }
            HubPublicationFact::PreviousTurnEnded { .. }
            | HubPublicationFact::Skills(_)
            | HubPublicationFact::StagedItems(_)
            | HubPublicationFact::Durable(_) => staged_facts.push(fact),
        }
    }
    Ok((staged_facts, steps, replay.into_values().collect()))
}

fn stage_item(
    history: &mut SessionHistory,
    item: session_event_model::TypedItemFact,
    observed_at_ms: u64,
) -> Result<Vec<StagedItemChange>, StagingRefused> {
    let applied = history.typed.apply(item, observed_at_ms);
    let staged = history.typed.take_staged();
    applied.map(|()| staged).map_err(|_| StagingRefused)
}

/// Tells the planned live text; a part the log refuses (an item already finished, a stale
/// revision) is told nothing more, and the item's finish still saves its whole text.
pub(crate) fn tell_live_text(
    writer: &SessionLogWriter,
    key: &SessionLogKey,
    live: Vec<LiveTextStep>,
) {
    for step in live {
        let told = match step {
            LiveTextStep::Begin {
                item_id,
                part_id,
                kind,
                part_revision,
            } => writer.begin_live_part(key, &item_id, &part_id, kind, part_revision),
            LiveTextStep::Append(addition) => writer.append_live_text(key, addition),
        };
        if let Err(refusal) = told {
            tracing::debug!(%refusal, "live text of a typed item was not told");
        }
    }
}
