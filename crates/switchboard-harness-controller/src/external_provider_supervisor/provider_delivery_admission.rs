//! What a delivery's admission asks of the session owner: the class it is admitted under and
//! the command the owner runs for it.

use collaboration_protocol::MessageDelivery;
use provider_session_machines::session_owner::{
    OwnerInput, PromptAdmission, SessionOwnerCommand, SteerOrigin,
};

use super::super::provider_admission_policy::{AdmissionClass, NoticeAdmissionPlacement};
use super::{DeliveryAdmission, ExactTurnSteer};
use crate::session_owner_notice::NoticePlacement;

impl DeliveryAdmission {
    /// Explicit queue requests and busy automatic deliveries need a queue. A steer
    /// can still join a running turn without waiting for a new one.
    pub(super) fn needs_queue(
        self,
        snapshot: &provider_session_machines::session_owner::SessionSnapshot,
    ) -> bool {
        use provider_session_machines::{
            session_lifecycle_machine::SessionLifecycle, session_turn_machine::SessionTurn,
        };
        match self {
            Self::Requested(MessageDelivery::Queue) | Self::QueueOnRun(_) => true,
            Self::Requested(MessageDelivery::Auto) => {
                if matches!(snapshot.turn, SessionTurn::Running { .. })
                    && snapshot
                        .projection
                        .capabilities
                        .as_ref()
                        .is_some_and(|report| report.steer)
                {
                    return false;
                }
                snapshot.turn != SessionTurn::Idle
                    || snapshot.unattributed_running
                    || !matches!(snapshot.lifecycle, SessionLifecycle::Live { .. })
            }
            _ => false,
        }
    }

    /// The admission class this delivery is admitted under.
    pub(crate) const fn admission_class(self) -> AdmissionClass {
        match self {
            Self::Requested(_) | Self::QueueOnRun(_) | Self::SteerExisting(_) => {
                AdmissionClass::OwnerPlaced
            }
            Self::Warm(_) => AdmissionClass::Independent,
            Self::Notice(run) => AdmissionClass::Notice {
                placement: match run.placement {
                    NoticePlacement::Direct => NoticeAdmissionPlacement::StartTurn,
                    NoticePlacement::Steer(_) => NoticeAdmissionPlacement::SteerExactTurn,
                },
            },
            #[cfg(any(test, feature = "test-support"))]
            Self::Direct => AdmissionClass::Independent,
        }
    }

    /// The command the session owner runs for `input`.
    pub(crate) fn owner_command(
        self,
        input: &OwnerInput,
        steering_supported: bool,
    ) -> SessionOwnerCommand {
        match self {
            Self::Requested(MessageDelivery::Auto) => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::DeliveryAuto { steering_supported },
            },
            Self::Requested(MessageDelivery::Queue) | Self::QueueOnRun(_) => {
                SessionOwnerCommand::Prompt {
                    input: input.clone(),
                    admission: PromptAdmission::Queue,
                }
            }
            Self::Requested(MessageDelivery::Steer) => SessionOwnerCommand::Steer {
                input: input.clone(),
                supported: steering_supported,
                origin: SteerOrigin::Named,
            },
            Self::SteerExisting(target) => SessionOwnerCommand::SteerExisting {
                input: input.clone(),
                supported: steering_supported,
                origin: match target {
                    ExactTurnSteer::Named { .. } => SteerOrigin::Named,
                    ExactTurnSteer::Auto { .. } => SteerOrigin::Auto,
                },
            },
            #[cfg(any(test, feature = "test-support"))]
            Self::Direct => SessionOwnerCommand::Prompt {
                input: input.clone(),
                admission: PromptAdmission::Direct,
            },
            Self::Warm(_) => SessionOwnerCommand::WarmPrompt(input.clone()),
            Self::Notice(run) => match run.placement {
                NoticePlacement::Direct => SessionOwnerCommand::Prompt {
                    input: input.clone(),
                    admission: PromptAdmission::DirectWhenIdle,
                },
                NoticePlacement::Steer(_) => SessionOwnerCommand::SteerExisting {
                    input: input.clone(),
                    supported: steering_supported,
                    origin: SteerOrigin::Notice,
                },
            },
        }
    }
}

use super::super::{ExternalProviderSupervisor, RuntimeBinding};
use super::{ObservedRunSubmissionError, owner_failure};
use crate::external_provider_supervisor::account_doors::DispatchLease;
use crate::session_owner_door::SessionOwnerAddress;
use collaboration_protocol::{OperationId, SessionRef};
use std::sync::Arc;

pub(crate) struct DeliveryDoor {
    pub(crate) runtime: Arc<RuntimeBinding>,
    pub(crate) owner: Arc<SessionOwnerAddress>,
    pub(crate) lease: Option<DispatchLease>,
}

impl DeliveryAdmission {
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed delivery refusal and exact-run cause"
    )]
    pub(crate) async fn resolve_door(
        self,
        supervisor: &ExternalProviderSupervisor,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<Option<DeliveryDoor>, ObservedRunSubmissionError> {
        if let Self::Warm(_) = self {
            let Some((runtime, lease)) = supervisor.passive_warm_door(target).await else {
                return Ok(None);
            };
            return Ok(runtime.owners.existing(target).map(|owner| DeliveryDoor {
                runtime,
                owner,
                lease,
            }));
        }
        let lease = supervisor.fence_dispatch(target, operation).await?;
        let (_, runtime) =
            supervisor.runtime_binding(&target.endpoint, operation, Some(target.clone()))?;
        let owner = if matches!(self, Self::Notice(_)) {
            let Some(owner) = runtime.owners.existing(target) else {
                return Ok(None);
            };
            owner
        } else {
            supervisor
                .session_owner_for(target)
                .map_err(|error| owner_failure(operation.clone(), target.clone(), error))?
        };
        Ok(Some(DeliveryDoor {
            runtime,
            owner,
            lease,
        }))
    }
}
