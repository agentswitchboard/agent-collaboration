use acp_client_runtime::{owner_session_stream::OwnerStreamTarget, owner_wire::OwnerAcpWire};
use provider_session_machines::{
    harness_lifecycle::{
        EventPort, EventRefusal, EventSendFuture, SessionLifecycleFact, StreamTurn, TransportRun,
    },
    session_owner::{OwnerAddress, OwnerEvent},
};
use std::sync::Arc;
use switchboard_harness_controller::session_owner_task::OwnerCompletionPort;
use tokio_util::sync::CancellationToken;
pub(super) fn stream_target(
    owner: OwnerAddress,
    run: TransportRun,
    wire: Arc<OwnerAcpWire>,
    completions: OwnerCompletionPort,
    retired: CancellationToken,
) -> OwnerStreamTarget {
    let events = Arc::new(OwnerStreamCompletions {
        owner,
        completions,
        retired: retired.clone(),
    });
    OwnerStreamTarget::for_lifecycle(run, wire, retired, events)
}

struct OwnerStreamCompletions {
    owner: OwnerAddress,
    completions: OwnerCompletionPort,
    retired: CancellationToken,
}

impl EventPort<SessionLifecycleFact> for OwnerStreamCompletions {
    fn send<'port>(&'port self, fact: SessionLifecycleFact) -> EventSendFuture<'port>
    where
        SessionLifecycleFact: 'port,
    {
        Box::pin(async move {
            let event = match fact {
                SessionLifecycleFact::ConversationReset {
                    run,
                    new_provider_session_id,
                } => OwnerEvent::ConversationReset {
                    run,
                    new_provider_session_id,
                },
                SessionLifecycleFact::Replay { run, history } => {
                    OwnerEvent::Replay { run, history }
                }
                SessionLifecycleFact::StreamFlush {
                    run,
                    turn,
                    observations,
                } => {
                    let StreamTurn::Observed(expected_turn) = turn else {
                        return Err(EventRefusal::Stopped);
                    };
                    OwnerEvent::StreamFlush {
                        run,
                        expected_turn,
                        observations,
                    }
                }
                SessionLifecycleFact::CatalogueObserved { run, update } => {
                    OwnerEvent::CatalogueObserved { run, update }
                }
                SessionLifecycleFact::SkillView { run, view } => {
                    OwnerEvent::SkillView { run, view }
                }
                SessionLifecycleFact::ObservedTurnLeaseRequested { run, turn } => {
                    OwnerEvent::ObservedTurnLeaseRequested { run, turn }
                }
                SessionLifecycleFact::ObservedActivity { run, activity } => {
                    OwnerEvent::ObservedActivity { run, activity }
                }
                SessionLifecycleFact::OwnTurnObserved { run, turn } => {
                    OwnerEvent::OwnTurnObserved { run, turn }
                }
                SessionLifecycleFact::ObservedTurnEnded { run, turn, outcome } => {
                    OwnerEvent::ObservedTurnEnded { run, turn, outcome }
                }
                SessionLifecycleFact::OutputLimit { run, turn } => {
                    OwnerEvent::OutputLimit { run, turn }
                }
                SessionLifecycleFact::RunObservationFailed { run } => OwnerEvent::RunLost(run),
            };
            self.completions
                .send_stream(self.owner, event, &self.retired)
                .await
                .map_err(|_| EventRefusal::Stopped)
        })
    }
}
