use crate::gateway_policy::refusal;
use crate::person_board_call::PersonBoardCall;
use crate::person_frame::PersonFrame;
use central_link_protocol::{CorrelationId, LinkCallRefusal};
use fleet_signin::person_proof::PersonSocketAttachment;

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
