//! Translate a committed ACP owner batch at the collaboration hub boundary.
//!
//! Every batch goes through the session's durable publisher: its lasting facts are forced
//! into the session log before the hub applies it, and the owner hears `Applied` only when
//! the hub covers both its stamp and its durable events.

use crate::session_owner_task::{OwnerCompletionPort, OwnerTaskError};
use provider_session_machines::{
    session_owner::{
        BatchId, HistoryAvailability, ObservedOwnTurn, OwnerAddress, OwnerEvent,
        PromptRecordingHold, PublicationBatch, PublicationFact, PublicationResult, RecordingWait,
        SessionPublication,
    },
    session_turn_machine::SessionTurn,
};
use router_clock::RuntimeClock;
use session_event_model::{SessionEvent, SessionState, TurnLostReason, TurnOutcome};
use std::sync::Arc;
use switchboard_session_events::{
    DurablePublicationOutcome, DurablePublisher, RecordingBehindReason, SessionSaves,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
    },
};
use tokio_util::task::TaskTracker;

pub struct SessionOwnerPublisher {
    pub(crate) saves: Arc<SessionSaves>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) deliveries: TaskTracker,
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
            saves: publisher.saves(),
            #[cfg(any(test, feature = "test-support"))]
            deliveries: TaskTracker::new(),
            publisher,
            clock,
            tasks,
            publications,
        }
    }

    /// Why no new turn may start now: the session log is behind (R48, D41).
    pub(crate) fn recording_wait(&self) -> Option<RecordingWait> {
        let behind = self.publisher.recording_behind()?;
        let hold = match behind.reason {
            RecordingBehindReason::Recovering => PromptRecordingHold::StartupRecovery,
            RecordingBehindReason::Overdue => PromptRecordingHold::OverdueRecords,
            RecordingBehindReason::Busy => PromptRecordingHold::FileBusy,
            RecordingBehindReason::Stalled => PromptRecordingHold::SaveStalled,
            RecordingBehindReason::Full => PromptRecordingHold::StorageFull,
            RecordingBehindReason::Damaged => PromptRecordingHold::FileDamaged,
            RecordingBehindReason::Unavailable => PromptRecordingHold::FileUnavailable,
        };
        let elapsed_ms = behind
            .behind_for
            .and_then(|time| i64::try_from(time.as_millis()).ok());
        Some(RecordingWait {
            hold,
            since_ms: elapsed_ms.map(|ms| self.clock.utc_now().timestamp_millis() - ms),
            behind_for: behind.behind_for,
        })
    }

    pub(crate) fn until_recording_current(&self) -> impl Future<Output = ()> + Send + 'static {
        self.publisher.until_recording_current()
    }

    pub fn publish(
        &self,
        owner: OwnerAddress,
        batch: PublicationBatch,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let completion = completions.reserve_observation(owner)?;
        let (id, published) = match adapt_batch(batch, self.clock.utc_now().timestamp()) {
            AdaptedBatch::Commit {
                id,
                facts,
                observed_at_seconds,
            } => (
                id,
                futures_util::future::Either::Left(self.publisher.publish_commit(
                    stamp(id),
                    facts,
                    observed_at_seconds,
                )),
            ),
            AdaptedBatch::Rebase { id, baseline } => (
                id,
                futures_util::future::Either::Right(
                    self.publisher.publish_rebase(stamp(id), *baseline),
                ),
            ),
        };
        #[cfg(any(test, feature = "test-support"))]
        let delivery = self.deliveries.token();
        self.tasks.spawn(self.publications.track_future(async move {
            #[cfg(any(test, feature = "test-support"))]
            let _delivery = delivery;
            let result = match published.await {
                DurablePublicationOutcome::Shown => PublicationResult::Applied(id),
                DurablePublicationOutcome::NotShown => PublicationResult::Refused(id),
            };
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
                SessionTurn::Idle => baseline
                    .own_turn
                    .and_then(ObservedOwnTurn::running_turn)
                    .map(|turn| turn.0.to_string()),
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
        PublicationFact::PartialReplayBoundary(_) => {
            hub.push(HubPublicationFact::PartialReplayBoundary);
            return;
        }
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
        PublicationFact::Live(SessionPublication::Closed(_) | SessionPublication::Unloaded(_)) => {
            SessionEvent::StateChanged {
                state: SessionState::Unloaded,
            }
        }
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
