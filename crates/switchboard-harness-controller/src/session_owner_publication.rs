//! Translate a committed ACP owner batch at the collaboration hub boundary.
//!
//! Every batch goes through the session's durable publisher: its lasting facts are forced
//! into the session log before the hub applies it, and the owner hears `Applied` only when
//! the hub covers both its stamp and its durable events.

use crate::session_owner_task::{OwnerCompletionPort, OwnerTaskError};
use provider_session_machines::{
    session_owner::{
        BatchId, HistoryAvailability, OwnerAddress, OwnerEvent, PublicationBatch, PublicationFact,
        PublicationResult, SessionPublication,
    },
    session_turn_machine::SessionTurn,
};
use router_clock::{ClockInstant, RuntimeClock};
use session_event_model::{SessionEvent, SessionState, TurnLostReason, TurnOutcome};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use switchboard_session_events::{
    DurablePublicationOutcome, DurablePublisher, NewTurnAdmission, PublicationSave,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
};
use tokio_util::task::TaskTracker;

/// Tracks actual outstanding work even after an owner deadline has expired.
/// Only replacement and shutdown diagnostics consume the count and age.
#[derive(Default)]
pub(crate) struct PendingPublications {
    state: Mutex<PublicationState>,
    pub(crate) settled: tokio::sync::Notify,
}

#[derive(Default)]
struct PublicationState {
    batches: BTreeMap<BatchId, (ClockInstant, PublicationSave)>,
    refused_during_stop: Option<usize>,
}

/// Registered before spawning so even an unpolled or panicking task settles its slot.
struct PublicationGuard {
    pending: Arc<PendingPublications>,
    id: BatchId,
    outcome: Option<DurablePublicationOutcome>,
}

impl PublicationGuard {
    fn settle(mut self, outcome: DurablePublicationOutcome) -> PublicationResult {
        self.outcome = Some(outcome);
        match outcome {
            DurablePublicationOutcome::Applied => PublicationResult::Applied(self.id),
            DurablePublicationOutcome::Refused
            | DurablePublicationOutcome::NotSaved
            | DurablePublicationOutcome::LogRefused(_) => PublicationResult::Refused(self.id),
        }
    }
}

impl Drop for PublicationGuard {
    fn drop(&mut self) {
        self.pending.finish(self.id, self.outcome);
    }
}

impl PendingPublications {
    fn state(&self) -> std::sync::MutexGuard<'_, PublicationState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn begin_stop(&self) {
        self.state().refused_during_stop.get_or_insert(0);
    }

    fn track(
        self: &Arc<Self>,
        id: BatchId,
        started: ClockInstant,
        save: PublicationSave,
    ) -> PublicationGuard {
        self.state().batches.insert(id, (started, save));
        PublicationGuard {
            pending: self.clone(),
            id,
            outcome: None,
        }
    }

    fn finish(&self, id: BatchId, outcome: Option<DurablePublicationOutcome>) {
        let mut state = self.state();
        let Some((_, save)) = state.batches.remove(&id) else {
            return;
        };
        if let Some(refused) = &mut state.refused_during_stop {
            let unsaved = match outcome {
                None => save.is_pending(),
                Some(
                    DurablePublicationOutcome::NotSaved | DurablePublicationOutcome::LogRefused(_),
                ) => true,
                Some(DurablePublicationOutcome::Applied | DurablePublicationOutcome::Refused) => {
                    false
                }
            };
            if unsaved {
                *refused += 1;
            }
            if state.batches.is_empty() {
                drop(state);
                self.settled.notify_waiters();
            }
        }
    }

    pub(crate) fn at_stop(
        &self,
        clock: &dyn RuntimeClock,
    ) -> crate::session_access_log::PublicationBacklog {
        let state = self.state();
        // Replacement reports all outstanding publications. A stop reports only
        // the ones whose log writes are still unconfirmed, never reader lag.
        let mut waiting_publications = 0;
        let oldest = state
            .batches
            .values()
            .filter(|(_, save)| state.refused_during_stop.is_none() || save.is_pending())
            .map(|(start, _)| {
                waiting_publications += 1;
                *start
            })
            .min();
        let oldest_ms = oldest.map_or(0, |start| {
            let age = clock.monotonic_now().saturating_duration_since(start);
            u64::try_from(age.as_millis()).unwrap_or(u64::MAX)
        });
        crate::session_access_log::PublicationBacklog {
            waiting_publications,
            refused_publications: state.refused_during_stop.unwrap_or_default(),
            oldest_unsaved_ms: oldest_ms,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.state().batches.is_empty()
    }
}

pub struct SessionOwnerPublisher {
    pub(crate) pending: Arc<PendingPublications>,
    publisher: DurablePublisher,
    clock: Arc<dyn RuntimeClock>,
    tasks: TaskTracker,
    publications: TaskTracker,
}

impl SessionOwnerPublisher {
    pub fn new(
        publisher: DurablePublisher,
        clock: Arc<dyn RuntimeClock>,
        tasks: TaskTracker,
        publications: TaskTracker,
    ) -> Self {
        Self {
            pending: Arc::default(),
            publisher,
            clock,
            tasks,
            publications,
        }
    }

    /// The session log's decision on whether a new turn may start now (R48, D41).
    pub(crate) fn new_turn_admission(&self) -> NewTurnAdmission {
        self.publisher.admit_new_turn()
    }

    pub fn publish(
        &self,
        owner: OwnerAddress,
        batch: PublicationBatch,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve_observation(owner)?;
        let started = self.clock.monotonic_now();
        let (id, save, published) = match adapt_batch(batch, self.clock.utc_now().timestamp()) {
            AdaptedBatch::Commit {
                id,
                facts,
                observed_at_seconds,
            } => {
                let (save, publication) =
                    self.publisher
                        .publish_tracked_commit(stamp(id), facts, observed_at_seconds);
                (id, save, futures_util::future::Either::Left(publication))
            }
            AdaptedBatch::Rebase { id, baseline } => (
                id,
                PublicationSave::default(),
                futures_util::future::Either::Right(
                    self.publisher.publish_rebase(stamp(id), *baseline),
                ),
            ),
        };
        let guard = self.pending.track(id, started, save);
        self.tasks.spawn(self.publications.track_future(async move {
            let result = guard.settle(published.await);
            completion.send(OwnerEvent::Publication(result));
        }));
        Ok(None)
    }
}

fn stamp(id: BatchId) -> HubPublicationStamp {
    HubPublicationStamp {
        incarnation: id.incarnation.0,
        sequence: id.sequence,
    }
}

enum AdaptedBatch {
    Commit {
        id: BatchId,
        facts: Vec<HubPublicationFact>,
        observed_at_seconds: i64,
    },
    Rebase {
        id: BatchId,
        baseline: Box<HubPublicationBaseline>,
    },
}

fn adapt_batch(batch: PublicationBatch, observed_at_seconds: i64) -> AdaptedBatch {
    match batch {
        PublicationBatch::Commit { id, facts } => {
            let mut hub = Vec::with_capacity(facts.len());
            for fact in facts {
                adapt_fact(fact, &mut hub);
            }
            AdaptedBatch::Commit {
                id,
                facts: hub,
                observed_at_seconds,
            }
        }
        PublicationBatch::Rebase {
            id,
            baseline,
            history,
        } => {
            let history = match history {
                HistoryAvailability::Available => HubHistoryAvailability::Available,
                HistoryAvailability::Unavailable => HubHistoryAvailability::Unavailable,
            };
            let current = baseline.projection;
            let active_turn_id = match baseline.turn {
                SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } => {
                    Some(turn.0.to_string())
                }
                SessionTurn::Idle => None,
            };
            AdaptedBatch::Rebase {
                id,
                baseline: Box::new(HubPublicationBaseline {
                    state: current.state,
                    turn_running: active_turn_id.is_some() || baseline.unattributed_running,
                    active_turn_id,
                    capabilities: current.capabilities,
                    settings: current.settings,
                    skills: current.skills,
                    history,
                }),
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn rebase_baseline_for_test(
    snapshot: provider_session_machines::session_owner::SessionSnapshot,
) -> Option<HubPublicationBaseline> {
    let batch = PublicationBatch::Rebase {
        id: BatchId {
            incarnation: snapshot.owner.incarnation,
            sequence: 1,
        },
        history: snapshot.history,
        baseline: Box::new(snapshot),
    };
    match adapt_batch(batch, 0) {
        AdaptedBatch::Rebase { baseline, .. } => Some(*baseline),
        AdaptedBatch::Commit { .. } => None,
    }
}

fn adapt_fact(fact: PublicationFact, hub: &mut Vec<HubPublicationFact>) {
    let event = match fact {
        PublicationFact::ReplayBoundary(_) => {
            hub.push(HubPublicationFact::ReplayBoundary);
            return;
        }
        PublicationFact::HistoryUnavailable(_) => {
            hub.push(HubPublicationFact::HistoryUnavailable);
            return;
        }
        PublicationFact::Skills { view, .. } => {
            hub.push(HubPublicationFact::Skills(view));
            return;
        }
        // A replayed item updates the typed view only; a streamed item is also saved to the
        // session log (R40, DEL-12).
        PublicationFact::ReplayItem { fact, .. } => {
            hub.push(HubPublicationFact::ReplayedItem(fact));
            return;
        }
        PublicationFact::StreamItem { fact, .. } => {
            hub.push(HubPublicationFact::Item(fact));
            return;
        }
        PublicationFact::Replay { event, .. } => {
            hub.push(HubPublicationFact::ReplayedEvent(event));
            return;
        }
        PublicationFact::Capabilities { report, .. } => SessionEvent::CapabilitiesChanged {
            capabilities: report,
        },
        PublicationFact::Settings { settings, .. } => SessionEvent::SettingsChanged { settings },
        PublicationFact::Stream { event, .. } => event,
        PublicationFact::Live(
            SessionPublication::Created(_) | SessionPublication::Activated { .. },
        ) => SessionEvent::StateChanged {
            state: SessionState::Idle,
        },
        PublicationFact::Live(SessionPublication::ActivityObserved { running, .. }) => {
            SessionEvent::StateChanged {
                state: if running {
                    SessionState::Running
                } else {
                    SessionState::Idle
                },
            }
        }
        PublicationFact::Live(SessionPublication::Closed(_)) => SessionEvent::StateChanged {
            state: SessionState::Closed,
        },
        PublicationFact::Live(SessionPublication::Unloaded(_)) => SessionEvent::StateChanged {
            state: SessionState::Unloaded,
        },
        PublicationFact::Live(SessionPublication::TurnStarted { turn, input, .. }) => {
            SessionEvent::TurnStarted {
                turn_id: turn.0.to_string(),
                input_id: input,
            }
        }
        PublicationFact::Live(SessionPublication::TurnEnded {
            turn,
            outcome,
            idle,
            ..
        }) => {
            if idle
                && matches!(
                    outcome,
                    TurnOutcome::Lost {
                        reason: TurnLostReason::ProviderRetired
                            | TurnLostReason::ProviderTurnFailed
                    }
                )
            {
                hub.push(HubPublicationFact::Event(SessionEvent::TurnEnded {
                    turn_id: turn.0.to_string(),
                    outcome,
                }));
                SessionEvent::StateChanged {
                    state: SessionState::Idle,
                }
            } else {
                SessionEvent::TurnEnded {
                    turn_id: turn.0.to_string(),
                    outcome,
                }
            }
        }
        PublicationFact::Live(SessionPublication::PreviousTurnEnded { turn, outcome, .. }) => {
            hub.push(HubPublicationFact::PreviousTurnEnded {
                turn_id: turn.0.to_string(),
                outcome,
            });
            return;
        }
        // The rich confirmed settings stream carries ACP's original option IDs.
        PublicationFact::Live(SessionPublication::SettingObserved { .. }) => return,
    };
    hub.push(HubPublicationFact::Event(event));
}

#[cfg(test)]
#[path = "session_owner_publication_test.rs"]
mod tests;
