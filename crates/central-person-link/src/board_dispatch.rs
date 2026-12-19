use super::{
    CorrelationId, LinkCallRefusal, PersonBoardCall, PersonFrame, PersonSocketAttachment, refusal,
};
/// Another organization is the only refusal before the floors are read.
pub(super) fn board(
    connection: &PersonSocketAttachment,
    correlation: CorrelationId,
    call: PersonBoardCall,
) -> PersonFrame {
    if call.target() != connection.organization() {
        return refusal(correlation, LinkCallRefusal::WrongTarget);
    }
    PersonFrame::Board { correlation, call }
}
