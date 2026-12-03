#![deny(clippy::wildcard_enum_match_arm)]
//! Every S4a refusal as the closed, actionable wire error (R12): a stable code, the stage
//! that refused, the class that says what the caller can do and its one next step. Errors
//! carry identities and field names only, never request text.
use crate::s4a_wake_model::WakeRefusal;
use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::WakeId;
use workspace_model::automation_timing::WakeState;
use workspace_model::central_mail::TimingRequirement;
use workspace_model::s4a_wake_wire::{
    WakeDeliveryState, WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeFieldName,
    WakeNextAction, WakeObservedState, WakeOperation, WakeOperationError,
};

/// One refusal before it names the operation it answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Refusal {
    pub(crate) code: WakeErrorCode,
    pub(crate) stage: WakeErrorStage,
    pub(crate) class: WakeErrorClass,
    pub(crate) next_action: WakeNextAction,
    /// A wake the request did not name but the refusal concerns: the slot holder of a send.
    pub(crate) other_wake: Option<WakeId>,
}

impl Refusal {
    fn new(
        code: WakeErrorCode,
        stage: WakeErrorStage,
        class: WakeErrorClass,
        next_action: WakeNextAction,
    ) -> Self {
        Self {
            code,
            stage,
            class,
            next_action,
            other_wake: None,
        }
    }

    pub(crate) fn invalid(code: WakeErrorCode, field: WakeFieldName, next: WakeNextAction) -> Self {
        Self::new(
            code,
            WakeErrorStage::Admission,
            WakeErrorClass::InvalidRequest { field },
            next,
        )
    }

    pub(crate) fn not_authorized(field: WakeFieldName) -> Self {
        Self::new(
            WakeErrorCode::NotAuthorized,
            WakeErrorStage::Authorization,
            WakeErrorClass::InvalidRequest { field },
            WakeNextAction::AskOwner,
        )
    }

    pub(crate) fn wake_not_found() -> Self {
        Self::new(
            WakeErrorCode::WakeNotFound,
            WakeErrorStage::Request,
            WakeErrorClass::InvalidRequest {
                field: WakeFieldName::WakeId,
            },
            WakeNextAction::FixRequest,
        )
    }

    pub(crate) fn delivery_not_found() -> Self {
        Self::new(
            WakeErrorCode::DeliveryNotFound,
            WakeErrorStage::Request,
            WakeErrorClass::InvalidRequest {
                field: WakeFieldName::DeliveryId,
            },
            WakeNextAction::FixRequest,
        )
    }

    pub(crate) fn target_not_found() -> Self {
        Self::new(
            WakeErrorCode::InvalidField,
            WakeErrorStage::Request,
            WakeErrorClass::InvalidRequest {
                field: WakeFieldName::Target,
            },
            WakeNextAction::FixRequest,
        )
    }

    /// The operation id was already used for another caller, kind or request.
    pub(crate) fn operation_id_reused() -> Self {
        Self::new(
            WakeErrorCode::OperationIdReused,
            WakeErrorStage::Request,
            WakeErrorClass::OperationConflict {},
            WakeNextAction::RefreshThenDecide,
        )
    }

    /// The wake's latest change is no longer the one the caller expected.
    pub(crate) fn change_moved() -> Self {
        Self::new(
            WakeErrorCode::ChangeMoved,
            WakeErrorStage::Lifecycle,
            WakeErrorClass::OperationConflict {},
            WakeNextAction::RefreshThenDecide,
        )
    }

    pub(crate) fn wake_state(current: WakeState, required: WakeState) -> Self {
        Self::new(
            WakeErrorCode::InvalidState,
            WakeErrorStage::Lifecycle,
            WakeErrorClass::PreconditionFailed {
                current_state: WakeObservedState::Wake { state: current },
                required_state: WakeObservedState::Wake { state: required },
            },
            WakeNextAction::RefreshThenDecide,
        )
    }

    /// The command found the wake with no occurrence left before its end: Central finished it
    /// (`current`) instead of doing what the command asked of a wake in `required`. Nothing
    /// is left to do; showing the wake gives its final state.
    pub(crate) fn finished_instead(current: WakeState, required: WakeState) -> Self {
        Self::new(
            WakeErrorCode::NoOccurrence,
            WakeErrorStage::Lifecycle,
            WakeErrorClass::PreconditionFailed {
                current_state: WakeObservedState::Wake { state: current },
                required_state: WakeObservedState::Wake { state: required },
            },
            WakeNextAction::NoneNeeded,
        )
    }

    pub(crate) fn delivery_state(
        code: WakeErrorCode,
        current: WakeDeliveryState,
        required: WakeDeliveryState,
    ) -> Self {
        Self::new(
            code,
            WakeErrorStage::Delivery,
            WakeErrorClass::PreconditionFailed {
                current_state: WakeObservedState::Delivery { state: current },
                required_state: WakeObservedState::Delivery { state: required },
            },
            WakeNextAction::RefreshThenDecide,
        )
    }

    /// The wire error for this refusal of `operation`.
    pub(crate) fn about(
        self,
        operation: &WakeOperation,
    ) -> Result<WakeOperationError, StoreFailure> {
        let mut error = WakeOperationError::about(
            operation,
            self.code,
            self.stage,
            self.class,
            self.next_action,
        )
        .map_err(|_| corrupt("s4a wake error next action"))?;
        if error.wake_id.is_none() {
            error.wake_id = self.other_wake;
        }
        Ok(error)
    }
}

/// The refusal a domain rule or machine gave, as the wire names it.
pub(crate) fn from_domain(refusal: &WakeRefusal) -> Refusal {
    use WakeErrorCode as Code;
    use WakeNextAction as Next;
    match refusal {
        WakeRefusal::TimingViolation { field, requirement } => {
            let code = match requirement {
                TimingRequirement::FiveMinuteGrid => Code::TimingOffGrid,
                TimingRequirement::WithinSevenDays => Code::TimingBeyondSevenDays,
                TimingRequirement::FutureTime => Code::TimingNotInFuture,
            };
            let next = match requirement {
                TimingRequirement::WithinSevenDays => Next::UseSchedule,
                TimingRequirement::FiveMinuteGrid | TimingRequirement::FutureTime => {
                    Next::FixRequest
                }
            };
            Refusal::invalid(code, timing_field(field), next)
        }
        WakeRefusal::TimeOutOfRange { field } => {
            Refusal::invalid(Code::TimeOutOfRange, timing_field(field), Next::FixRequest)
        }
        WakeRefusal::InvalidInput { field } => {
            Refusal::invalid(Code::InvalidField, timing_field(field), Next::FixRequest)
        }
        WakeRefusal::ExpiryRequired => Refusal::invalid(
            Code::ExpiryRequired,
            WakeFieldName::Expiry,
            Next::FixRequest,
        ),
        WakeRefusal::LifetimeTooLong { .. } => Refusal::invalid(
            Code::LifetimeTooLong,
            WakeFieldName::Expiry,
            Next::UseSchedule,
        ),
        WakeRefusal::NoOccurrence => {
            Refusal::invalid(Code::NoOccurrence, WakeFieldName::Timing, Next::FixRequest)
        }
        WakeRefusal::WakeExists {
            existing_wake_id, ..
        } => Refusal {
            other_wake: Some(existing_wake_id.clone()),
            ..Refusal::invalid(
                Code::WakeExists,
                WakeFieldName::OnExisting,
                Next::FixRequest,
            )
        },
        WakeRefusal::NotAuthorized => Refusal::not_authorized(WakeFieldName::WakeId),
        WakeRefusal::InvalidState { current, required } => Refusal::wake_state(*current, *required),
        WakeRefusal::WakeExpired => Refusal::new(
            Code::WakeExpired,
            WakeErrorStage::Lifecycle,
            WakeErrorClass::PreconditionFailed {
                current_state: WakeObservedState::Wake {
                    state: WakeState::Finished {
                        reason: workspace_model::automation_timing::FinishReason::TimeLimit,
                    },
                },
                required_state: WakeObservedState::Wake {
                    state: WakeState::Active,
                },
            },
            Next::NoneNeeded,
        ),
        WakeRefusal::StaleAttempt | WakeRefusal::DeliverySuperseded => Refusal::delivery_state(
            Code::DeliverySuperseded,
            WakeDeliveryState::NotDelivered,
            WakeDeliveryState::Uncertain,
        ),
        WakeRefusal::DeliveryAlreadyOpen => Refusal::delivery_state(
            Code::DeliveryAlreadyOpen,
            WakeDeliveryState::Undispatched,
            WakeDeliveryState::NotDelivered,
        ),
        WakeRefusal::InvalidIdentifier => Refusal::new(
            Code::CentralUnavailable,
            WakeErrorStage::Admission,
            WakeErrorClass::BrieflyUnavailable {},
            Next::RetrySameOperation,
        ),
    }
}

/// The wire field a timing refusal names, from the rule's own field name.
fn timing_field(field: &str) -> WakeFieldName {
    match field {
        "timing.at" => WakeFieldName::TimingAt,
        "timing.seconds" => WakeFieldName::TimingSeconds,
        "timing.expression" => WakeFieldName::TimingExpression,
        "timing.timezone" => WakeFieldName::TimingTimezone,
        "expiry" => WakeFieldName::Expiry,
        "expiry.at" => WakeFieldName::ExpiryAt,
        "expiry.seconds" => WakeFieldName::ExpirySeconds,
        _ => WakeFieldName::Timing,
    }
}

#[cfg(test)]
#[path = "s4a_wake_errors_test.rs"]
mod tests;
