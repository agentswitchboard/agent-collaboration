use super::{RegistrationDisposition, project_failure};
use fleet_identity_protocol::RegisterSessionRefusal;
use switchboard_session_registration::RegistrationFailure as Failure;

#[test]
fn only_explicit_central_decisions_are_refusals() {
    for failure in [
        Failure::Refused(RegisterSessionRefusal::WorkspaceNotAllowed {}),
        Failure::AlreadyRegistered,
        Failure::AddressEnded,
    ] {
        assert_eq!(
            project_failure(failure, false).disposition,
            RegistrationDisposition::CentralRefused
        );
    }
}

#[test]
fn shutdown_leaves_registration_uncertain() {
    assert_eq!(
        project_failure(Failure::LinkChanged, true).disposition,
        RegistrationDisposition::Stopping
    );
}

#[test]
fn a_local_failure_or_a_lost_register_answer_does_not_imply_central_refusal() {
    for failure in [
        Failure::Store,
        Failure::KeyUnavailable,
        Failure::PossiblySent,
        Failure::Authority,
        Failure::LinkChanged,
    ] {
        assert_eq!(
            project_failure(failure, false).disposition,
            RegistrationDisposition::NotKept
        );
    }
}
