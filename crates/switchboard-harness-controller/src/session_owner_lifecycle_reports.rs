//! Address harness observations to the owner and its exact run.

use crate::session_owner_task::{OwnerCompletionPort, OwnerTaskError, SessionOwnerHandle};
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{
        CallbackAdmission, EventPort, EventRefusal, EventSendFuture, HarnessOwnerEvents,
        HarnessProvider, OwnerHarnessBinding, SessionHarnessPayloads, SessionLifecycleFact,
        SessionLifecyclePort, StreamTurn,
    },
    session_lifecycle_machine::{LoadAttempt, SessionLifecycle},
    session_owner::{OwnerAddress, OwnerEvent, RunAttempt, SessionSnapshot},
    session_turn_machine::SessionTurn,
};
use session_event_model::{ProviderAuthStatus, SessionEvent};
use std::sync::Arc;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub type OwnerHarnessPayloads = SessionHarnessPayloads<
    crate::external_provider_approval_context::ExternalProviderApprovalContext,
>;
test_visible! {
    pub(crate) type SessionHarnessBinding = Box<dyn OwnerHarnessBinding<OwnerHarnessPayloads>>;
}
pub type SessionHarnessProvider = dyn HarnessProvider<OwnerHarnessPayloads>;

#[cfg(any(test, feature = "test-support"))]
type HarnessLossHold = Box<dyn Fn() -> Option<tokio::sync::oneshot::Receiver<()>> + Send + Sync>;

test_visible! {
    pub(crate) struct BoundSessionHarness {
        pub binding: SessionHarnessBinding,
        pub observations: Arc<SessionOwnerLifecycleReports>,
    }
}

test_visible! {
    pub(crate) struct SessionOwnerLifecycleReports {
        address: OwnerAddress,
        completions: OwnerCompletionPort,
        snapshots: watch::Receiver<SessionSnapshot>,
        stopped: CancellationToken,
        #[cfg(any(test, feature = "test-support"))]
        harness_loss_hold: Option<HarnessLossHold>,
    }
}

test_visible! {
    #[derive(Clone, Copy)]
    pub(crate) enum LifecycleObservationScope {
        Creating,
        Restoring(RunAttempt<LoadAttempt>),
        Activated(SessionGeneration),
    }
}

impl SessionOwnerLifecycleReports {
    pub fn new(
        address: OwnerAddress,
        handle: &SessionOwnerHandle,
        stopped: CancellationToken,
    ) -> Self {
        Self {
            address,
            completions: handle.completion_port(),
            snapshots: handle.snapshots(),
            stopped,
            #[cfg(any(test, feature = "test-support"))]
            harness_loss_hold: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_harness_loss_hold(mut self, hold: HarnessLossHold) -> Self {
        self.harness_loss_hold = Some(hold);
        self
    }

    pub fn observed_at(
        self: &Arc<Self>,
        scope: LifecycleObservationScope,
        retired: CancellationToken,
    ) -> SessionLifecyclePort {
        Arc::new(SessionRunLifecycleReports {
            owner: Arc::clone(self),
            scope,
            retired,
        })
    }
}

impl HarnessOwnerEvents<ProviderAuthStatus> for SessionOwnerLifecycleReports {
    fn report_harness_gone(&self) -> EventSendFuture<'_> {
        Box::pin(async move {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(hold) = self.harness_loss_hold.as_ref().and_then(|hold| hold()) {
                let _test_released = hold.await;
            }
            self.completions
                .send_lifecycle_observation(self.address, OwnerEvent::ConnectionLost, &self.stopped)
                .await
        })
    }

    fn report_connection_auth(&self, status: ProviderAuthStatus) -> CallbackAdmission {
        let snapshot = self.snapshots.borrow().clone();
        let (SessionLifecycle::Live { generation }, Some(mut capabilities)) =
            (snapshot.lifecycle, snapshot.projection.capabilities)
        else {
            return CallbackAdmission::Ended;
        };
        capabilities.auth_status = status;
        inline_admission(
            self.completions
                .reserve_observation(self.address)
                .map(|reply| {
                    reply.send(OwnerEvent::Stream {
                        run: generation,
                        expected_turn: None,
                        event: SessionEvent::CapabilitiesChanged { capabilities },
                    });
                }),
        )
    }
}

pub(crate) fn inline_admission(result: Result<(), OwnerTaskError>) -> CallbackAdmission {
    match result {
        Ok(()) => CallbackAdmission::Admitted,
        Err(_) => CallbackAdmission::Unavailable,
    }
}

struct SessionRunLifecycleReports {
    owner: Arc<SessionOwnerLifecycleReports>,
    scope: LifecycleObservationScope,
    retired: CancellationToken,
}

impl EventPort<SessionLifecycleFact> for SessionRunLifecycleReports {
    fn send<'port>(&'port self, fact: SessionLifecycleFact) -> EventSendFuture<'port>
    where
        SessionLifecycleFact: 'port,
    {
        Box::pin(async move {
            let event = self.event(fact)?;
            self.owner
                .completions
                .send_lifecycle_observation(self.owner.address, event, &self.retired)
                .await
        })
    }
}

impl SessionRunLifecycleReports {
    fn event(&self, fact: SessionLifecycleFact) -> Result<OwnerEvent, EventRefusal> {
        let LifecycleObservationScope::Activated(generation) = self.scope else {
            return match (self.scope, fact) {
                (
                    LifecycleObservationScope::Restoring(attempt),
                    SessionLifecycleFact::Replay { run, history },
                ) if attempt == run => Ok(OwnerEvent::Replay { run, history }),
                _ => Err(EventRefusal::Retired),
            };
        };
        match fact {
            SessionLifecycleFact::StreamFlush {
                run,
                turn,
                observations,
            } if run == generation => Ok(OwnerEvent::StreamFlush {
                run,
                expected_turn: self.expected_turn(run, turn)?,
                observations,
            }),
            SessionLifecycleFact::ConversationReset {
                run,
                new_provider_session_id,
            } if run == generation => Ok(OwnerEvent::ConversationReset {
                run,
                new_provider_session_id,
            }),
            SessionLifecycleFact::CatalogueObserved { run, update } if run == generation => {
                Ok(OwnerEvent::CatalogueObserved { run, update })
            }
            SessionLifecycleFact::SkillView { run, view } if run == generation => {
                Ok(OwnerEvent::SkillView { run, view })
            }
            SessionLifecycleFact::ObservedTurnLeaseRequested { run, turn } if run == generation => {
                Ok(OwnerEvent::ObservedTurnLeaseRequested { run, turn })
            }
            SessionLifecycleFact::ObservedActivity { run, activity } if run == generation => {
                Ok(OwnerEvent::ObservedActivity { run, activity })
            }
            SessionLifecycleFact::OwnTurnObserved { run, turn } if run == generation => {
                Ok(OwnerEvent::OwnTurnObserved { run, turn })
            }
            SessionLifecycleFact::ObservedTurnEnded { run, turn, outcome } if run == generation => {
                Ok(OwnerEvent::ObservedTurnEnded { run, turn, outcome })
            }
            SessionLifecycleFact::OutputLimit { run, turn } if run == generation => {
                Ok(OwnerEvent::OutputLimit { run, turn })
            }
            SessionLifecycleFact::RunObservationFailed { run } if run == generation => {
                Ok(OwnerEvent::RunLost(run))
            }
            _ => Err(EventRefusal::Retired),
        }
    }

    /// The turn a stream observation names, or the owner's current one when the producer
    /// left it to ingress; a retired run is refused.
    fn expected_turn(
        &self,
        run: SessionGeneration,
        turn: StreamTurn,
    ) -> Result<Option<provider_session_machines::session_turn_machine::TurnId>, EventRefusal> {
        match turn {
            StreamTurn::Observed(turn) => Ok(turn),
            StreamTurn::AtIngress => {
                let snapshot = self.owner.snapshots.borrow().clone();
                if !matches!(snapshot.lifecycle,
                    SessionLifecycle::Live { generation: live }
                    | SessionLifecycle::Closing { generation: live, .. } if live == run)
                {
                    return Err(EventRefusal::Retired);
                }
                Ok(match snapshot.turn {
                    SessionTurn::Idle => None,
                    SessionTurn::Running { turn } | SessionTurn::Cancelling { turn } => Some(turn),
                })
            }
        }
    }
}
