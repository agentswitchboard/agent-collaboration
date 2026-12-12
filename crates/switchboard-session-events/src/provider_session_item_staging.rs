//! An owner batch staged against the session's typed view before its save (DEL-12, R47).
//!
//! The typed view is the one owner of item ids and places. Each owner batch is staged against
//! it in the owner's order, while the durable publisher holds the session's history: its items
//! are given their ids, places and groups, and the session log's events and live text for them
//! are planned from exactly those items. The staged changes ride the batch to the inbox and are
//! shown only when the inbox applies the saved batch. The history stays held until the batch's
//! save is submitted, so the Router's own user message can never be placed between an item's
//! staging and the save that opens it.

use std::{sync::Arc, time::Duration};

use message_board::SessionRef;
use switchboard_session_log::{SessionLogEventContext, SessionLogEventPayload, SessionLogKey};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::super::typed_items::{ItemLogPlan, ItemLogStep, ItemLogUndo};
use super::super::{ProviderSessionEventHub, SessionHistory};
use super::{
    HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubSessionInbox,
    StagedItemChange, StagedItemChanges, session_log_facts::lasting_log_fact,
};
use crate::{SessionLogWriter, session_log_writer::LiveTextStep};

/// One owner batch staged against the typed view and planned against `log_record`.
/// Retaining `steps` lets a coalesced run re-plan against the reverted `log_record` without
/// re-allocating any item id or place should the combined save hit `LogRefused`.
pub(crate) struct PlannedCommit {
    pub(crate) facts: Vec<HubPublicationFact>,
    pub(crate) steps: Vec<ItemLogStep>,
    pub(crate) events: Vec<(SessionLogEventPayload, SessionLogEventContext)>,
    pub(crate) live: Vec<(usize, LiveTextStep)>,
    pub(crate) undo: ItemLogUndo,
}

impl PlannedCommit {
    /// A batch with nothing to stage against (no hub): only its lasting turn facts are saved.
    pub(crate) fn unstaged(facts: Vec<HubPublicationFact>) -> Self {
        let events = facts
            .iter()
            .filter_map(lasting_log_fact)
            .map(|payload| (payload, SessionLogEventContext::default()))
            .collect();
        Self {
            facts,
            steps: Vec::new(),
            events,
            live: Vec::new(),
            undo: ItemLogUndo::default(),
        }
    }
}

/// Held `SessionHistory` guard for staging a single or coalesced commit run.
pub(crate) struct StagedSessionLock {
    history: OwnedMutexGuard<SessionHistory>,
    observed_at_ms: u64,
}

impl StagedSessionLock {
    /// Stages `facts` against the typed view once (allocating ids and places once) and plans
    /// the resulting session-log events and live text against `log_record`.
    pub(crate) fn stage_and_plan(
        &mut self,
        facts: Vec<HubPublicationFact>,
    ) -> Result<PlannedCommit, StagingRefused> {
        self.history.typed.begin_staging();
        let staged = stage_facts(&mut self.history, facts, self.observed_at_ms);
        self.history.typed.end_staging();
        let (facts, steps) = staged?;
        let plan = self.history.typed.log_record.plan_batch(steps.clone());
        Ok(PlannedCommit {
            facts,
            steps,
            events: plan.events,
            live: plan.live,
            undo: plan.undo,
        })
    }

    /// Re-plans already-staged `steps` against the current `log_record` (used when a coalesced
    /// run rolls back on `LogRefused` and replays commits one by one).
    pub(crate) fn replan_staged(&mut self, steps: Vec<ItemLogStep>) -> ItemLogPlan {
        self.history.typed.log_record.plan_batch(steps)
    }
}

/// Nothing of the batch was staged, saved or shown: the session's history stayed held past the
/// publisher's wait, or the view could not give an item a valid id or time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StagingRefused;

impl ProviderSessionEventHub {
    /// The session's history, once no one else holds it; `None` when it stays held past
    /// `wait` on the writer's clock, as a full inbox refuses a batch after the same wait.
    async fn owned_history_within(
        &self,
        session: &SessionRef,
        writer: &SessionLogWriter,
        wait: Duration,
    ) -> Option<OwnedMutexGuard<SessionHistory>> {
        let history = self
            .histories
            .lock()
            .await
            .entry(session.clone())
            .or_insert_with(|| Arc::new(Mutex::new(SessionHistory::new(self.subscriber_capacity))))
            .clone();
        let clock = writer.clock();
        let deadline = clock.monotonic_now().after(wait);
        router_clock::timeout_at(clock.as_ref(), deadline, history.lock_owned())
            .await
            .ok()
    }

    /// Acquires `SessionHistory` for staging a commit run and seeds the persisted place floor
    /// if not yet known. Fails closed with [`StagingRefused`] before mutating the allocator if
    /// `next_item_place` errors or the history lock stays held past `wait` (B5).
    pub(crate) async fn lock_staging_history(
        &self,
        session: &SessionRef,
        writer: &Arc<SessionLogWriter>,
        key: &SessionLogKey,
        wait: Duration,
    ) -> Result<StagedSessionLock, StagingRefused> {
        let mut history = self
            .owned_history_within(session, writer, wait)
            .await
            .ok_or(StagingRefused)?;
        if history.typed.needs_place_floor() {
            let next_place = writer.next_item_place(key).await.map_err(|error| {
                tracing::warn!(
                    %error,
                    "could not read session log's next item place; refusing batch staging"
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

    /// Acquires `SessionHistory` to re-plan already-staged steps during individual replay after
    /// a coalesced `LogRefused` rollback.
    pub(crate) async fn lock_replan_history(
        &self,
        session: &SessionRef,
    ) -> Option<StagedSessionLock> {
        let history = self.histories.lock().await.get(session).cloned()?;
        let history = history.lock_owned().await;
        let observed_at_ms = u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0);
        Some(StagedSessionLock {
            history,
            observed_at_ms,
        })
    }

    /// Stages an owner rebase: the allocator starts again as the inbox will reset what readers
    /// are shown when it applies the rebase. Refused when the history stays held past `wait`.
    pub(crate) async fn stage_owner_rebase(
        &self,
        session: &SessionRef,
        inbox: &HubSessionInbox,
        baseline: &HubPublicationBaseline,
        writer: &SessionLogWriter,
        wait: Duration,
    ) -> Result<(), StagingRefused> {
        let mut history = self
            .owned_history_within(session, writer, wait)
            .await
            .ok_or(StagingRefused)?;
        let replace_items =
            inbox.displaces_projection() || baseline.history == HubHistoryAvailability::Unavailable;
        history.typed.begin_staging();
        history.typed.reset_allocator(
            replace_items,
            baseline.active_turn_id.as_deref(),
            baseline.turn_running,
        );
        history.typed.end_staging();
        Ok(())
    }

    /// Takes back what one or more staged batches noted in `log_record`, in reverse order.
    pub(crate) async fn revert_staged_logs(&self, session: &SessionRef, undos: Vec<ItemLogUndo>) {
        let history = self.histories.lock().await.get(session).cloned();
        if let Some(history) = history {
            let mut history = history.lock().await;
            for undo in undos.into_iter().rev() {
                history.typed.log_record.revert(undo);
            }
        }
    }
}

type StagedFacts = (Vec<HubPublicationFact>, Vec<ItemLogStep>);

/// Each fact in order: typed items staged, turn boundaries observed, lasting facts noted.
fn stage_facts(
    history: &mut SessionHistory,
    facts: Vec<HubPublicationFact>,
    observed_at_ms: u64,
) -> Result<StagedFacts, StagingRefused> {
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
            // A replayed item takes its place in the view in order, but is never saved again.
            HubPublicationFact::ReplayedItem(item) => {
                let staged = stage_item(history, item, observed_at_ms)?;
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
            HubPublicationFact::ReplayBoundary | HubPublicationFact::HistoryUnavailable => {
                history.typed.reset_allocator(true, None, false);
                staged_facts.push(fact);
            }
            HubPublicationFact::PreviousTurnEnded { .. }
            | HubPublicationFact::Skills(_)
            | HubPublicationFact::StagedItems(_)
            | HubPublicationFact::Durable(_) => staged_facts.push(fact),
        }
    }
    Ok((staged_facts, steps))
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
