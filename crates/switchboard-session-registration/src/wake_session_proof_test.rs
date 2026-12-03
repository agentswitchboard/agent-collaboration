use switchboard_message_system::{
    CentralWorkRefusal, CentralWorkRefusalStatus as Status, MessageSystemReason as Reason,
    wake_tool_port::WakeToolRefusal,
};

use super::project_wake_link_refusal;

fn assert_deferred(status: Status, reason: Reason) {
    assert_eq!(
        project_wake_link_refusal(CentralWorkRefusal { status, reason }),
        Err(WakeToolRefusal::NoCentralLink),
        "{status:?} must keep the guarded Wake retryable"
    );
}

#[test]
fn a_superseded_run_defers_wake_proof() {
    assert_deferred(Status::RunRetired, Reason::AnotherRunTookOver);
}

#[test]
fn a_stopping_run_defers_wake_proof() {
    assert_deferred(Status::Stopping, Reason::NoReason);
}

#[test]
fn a_stopped_run_defers_wake_proof() {
    assert_deferred(Status::Stopped, Reason::NoReason);
}

#[test]
fn a_connecting_link_still_defers_wake_proof() {
    assert_deferred(Status::Connecting, Reason::NoReason);
}

#[test]
fn enrollment_absence_ending_and_mismatch_are_definitive() {
    for (status, reason) in [
        (Status::NotEnrolled, Reason::NoReason),
        (Status::EnrollmentEnded, Reason::EnrollmentEndingPending),
        (Status::EnrollmentMismatch, Reason::WrongEnrollment),
    ] {
        assert_eq!(
            project_wake_link_refusal(CentralWorkRefusal { status, reason }),
            Ok(None),
            "{status:?} must remain definitive"
        );
    }
}
