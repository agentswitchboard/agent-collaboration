//! A new write answer cannot be translated into an old answer without changing its meaning.
use crate::{CentralCallReply, DataFrame, ProtocolError, TypedCallResult};
use workspace_model::s4b_schedule_wire::ScheduleOperationKind as Kind;
pub(super) fn check(frame: &DataFrame, reader: u16) -> Result<(), ProtocolError> {
    if let DataFrame::CallMac { request, .. } = frame
        && let crate::MacCall::StartScheduleRun(start) = request.as_ref()
        && start.body.fresh_launch.is_some()
    {
        return Err(ProtocolError::VocabularyTooOld {
            required: 8,
            reader,
        });
    }
    if let DataFrame::CentralCallReply { result, .. } = frame
        && let TypedCallResult::Answered {
            reply: CentralCallReply::ScheduleCommand(envelope),
        } = result.as_ref()
        && matches!(
            envelope.body.subject.kind,
            Kind::UpdateTiming
                | Kind::CreateInstruction
                | Kind::UpdateInstructionTemplate
                | Kind::ShowInstruction
                | Kind::ListInstructions
                | Kind::ListInstructionRevisions
                | Kind::Export
                | Kind::Import
        )
    {
        return Err(ProtocolError::VocabularyTooOld {
            required: 8,
            reader,
        });
    }
    Ok(())
}
