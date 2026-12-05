use switchboard_coordination_ports::message_tools::MessageSubmitRefusal;
use switchboard_message_custody::custody_submission::SubmitRefusal;

use super::submit_refusal;

#[test]
fn an_unadmitted_sender_keeps_its_own_code_apart_from_central_unavailable() {
    // Arrange
    let cases = [
        (
            SubmitRefusal::SessionNotAdmitted,
            MessageSubmitRefusal::SessionNotAdmitted,
        ),
        (
            SubmitRefusal::CentralUnavailable,
            MessageSubmitRefusal::CentralUnavailable,
        ),
    ];

    for (custody, expected) in cases {
        let shown = format!("{custody:?}");

        // Act
        let projected = submit_refusal(custody);

        // Assert
        assert_eq!(projected, expected, "{shown}");
    }
}
