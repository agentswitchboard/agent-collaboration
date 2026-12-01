//! The decision log's own contract (guard map G45). The reducer never hands the store a
//! not-visible or conflicting reply to retain, so the log's refusal is reached here.
use approval_request_protocol::{Answer, OfferedOptionId};
use fleet_identity_protocol::OrganizationId;

use crate::approval_decision_log::ApprovalDecisionLogKey;
use crate::{ApprovalDecideInput, ApprovalDecisionReply, ApprovalRequestRowId};

fn log_id(number: u16) -> String {
    format!("019ac19f-aa00-7000-8000-00000000{number:04x}")
}

#[test]
fn not_visible_and_conflicting_replies_are_never_retained() {
    // Arrange
    let organization = OrganizationId::try_from(log_id(0x7100)).unwrap();
    let input = ApprovalDecideInput {
        request_id: log_id(0x7101).parse().unwrap(),
        operation_id: log_id(0x7102).parse().unwrap(),
        value: Answer::Approval {
            option_id: OfferedOptionId::new(1).unwrap(),
        },
    };
    let key = ApprovalDecisionLogKey::new(
        &organization,
        log_id(0x7103).parse().unwrap(),
        &input,
        approval_request_protocol::CentralTime::from_timestamp_millis(0).unwrap(),
    )
    .unwrap();
    let row = ApprovalRequestRowId::parse(&log_id(0x7104)).unwrap();

    for reply in [
        ApprovalDecisionReply::NotVisible {},
        ApprovalDecisionReply::OperationConflict {},
    ] {
        // Act
        let retained = key.retain(&row, &reply);

        // Assert
        assert!(
            retained.is_err(),
            "a {reply:?} reply was retained in the decision log"
        );
    }
}
