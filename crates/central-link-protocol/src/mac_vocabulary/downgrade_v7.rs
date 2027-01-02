//! Earlier readers cannot represent a lease as a decision actor.
use crate::{
    CentralCallReply, DataFrame, LinkCallRefusal, MacCall, ProtocolError, TypedCallResult,
};
use approval_request_protocol::{
    DecideApprovalAsSessionReply, DecidedBy, HolderEnding, PassOnApprovalReply, PrivateEnding,
    ReadApprovalForSessionReply,
};

pub(super) fn adapt_data_frame_below_7(
    frame: &DataFrame,
    reader: u16,
) -> Result<Option<DataFrame>, ProtocolError> {
    let too_old = ProtocolError::VocabularyTooOld {
        required: 7,
        reader,
    };
    if let DataFrame::CallMac { request, .. } = frame
        && (matches!(
            request.as_ref(),
            MacCall::ActivateApprovalLease(_) | MacCall::ClearApprovalLease(_)
        ) || matches!(request.as_ref(), MacCall::DeliverEnding(call) if matches!(call.body.ending(),
            PrivateEnding::ProviderApproval { ending: HolderEnding::Decided { by: DecidedBy::ApprovalLease { .. }, .. } }
            | PrivateEnding::ProviderQuestion { ending: HolderEnding::Decided { by: DecidedBy::ApprovalLease { .. }, .. } }
        )))
    {
        return Err(too_old);
    }
    let DataFrame::CentralCallReply {
        correlation_id,
        result,
    } = frame
    else {
        return Ok(None);
    };
    let TypedCallResult::Answered { reply } = result.as_ref() else {
        return Ok(None);
    };
    if matches!(
        reply,
        CentralCallReply::ActivateApprovalLeaseAck(_) | CentralCallReply::ExpireApprovalLease(_)
    ) {
        return Err(too_old);
    }
    // List summaries carry only the ending kind, never a decision actor.
    let incompatible = matches!(reply, CentralCallReply::ReadApprovalForSession(call)
        if matches!(&call.body, ReadApprovalForSessionReply::Request { view } if view.has_lease_attribution()))
        || matches!(reply, CentralCallReply::DecideApprovalAsSession(call)
            if matches!(&call.body, DecideApprovalAsSessionReply::AlreadyDecided { by: DecidedBy::ApprovalLease { .. }, .. }))
        || matches!(reply, CentralCallReply::PassOnApproval(call)
            if matches!(&call.body, PassOnApprovalReply::PassedOnAndDecided { .. }
                | PassOnApprovalReply::AlreadyDecided { by: DecidedBy::ApprovalLease { .. }, .. }));
    Ok(incompatible.then(|| DataFrame::CentralCallReply {
        correlation_id: correlation_id.clone(),
        result: Box::new(TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault,
        }),
    }))
}
