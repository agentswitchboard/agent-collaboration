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
    /// The admission class this delivery is admitted under.
    pub(super) const fn admission_class(self) -> AdmissionClass {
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
            #[cfg(test)]
            Self::Direct => AdmissionClass::Independent,
        }
    }

    /// The command the session owner runs for `input`.
    pub(super) fn owner_command(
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
            #[cfg(test)]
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
