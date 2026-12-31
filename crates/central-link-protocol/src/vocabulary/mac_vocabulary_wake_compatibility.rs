//! A pre-recovery Mac can look up an operation made by a newer Mac. Fail
//! that read explicitly rather than misreporting a retry as another action.
use crate::{CentralCallReply, DataFrame, LinkCallRefusal, ProtocolError, TypedCallResult};
use workspace_model::s4a_wake_wire::{
    WakeAnswer, WakeOperationKind, WakeOperationStatus, WakeResult,
};

pub(super) fn older_wake_reply(
    frame: &DataFrame,
    reader: u16,
) -> Result<Option<DataFrame>, ProtocolError> {
    let DataFrame::CentralCallReply {
        correlation_id,
        result,
    } = frame
    else {
        return Ok(None);
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::WakeCommand(envelope),
    } = result.as_ref()
    else {
        return Ok(None);
    };
    let recovery = |kind| {
        matches!(
            kind,
            WakeOperationKind::RetryDelivery | WakeOperationKind::DiscardDelivery
        )
    };
    if recovery(envelope.body.subject.kind) {
        // Only a new caller could have asked for this write. Do not translate
        // a committed outcome into a refusal that claims it never happened.
        return Err(ProtocolError::VocabularyTooOld {
            required: 7,
            reader,
        });
    }
    let WakeResult::Answered(WakeAnswer::OperationShown { status, .. }) = &envelope.body.result
    else {
        return Ok(None);
    };
    let unsupported = match status {
        WakeOperationStatus::Applied { answer } => matches!(
            answer.as_ref(),
            WakeAnswer::DeliveryRetryScheduled { .. } | WakeAnswer::RetiredDeliveryDiscarded { .. }
        ),
        WakeOperationStatus::InProgress { kind } | WakeOperationStatus::Uncertain { kind } => {
            recovery(*kind)
        }
        WakeOperationStatus::Failed { .. } | WakeOperationStatus::NotFound {} => false,
    };
    Ok(unsupported.then(|| DataFrame::CentralCallReply {
        correlation_id: correlation_id.clone(),
        result: Box::new(TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault,
        }),
    }))
}
