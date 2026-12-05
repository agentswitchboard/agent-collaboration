use switchboard_message_system::{
    CentralWorkRefusal, CentralWorkRefusalStatus as Status, MessageSystemReason as Reason,
    wake_tool_port::WakeToolRefusal,
};

use super::{WakeSessionProof, project_wake_link_refusal};
use switchboard_message_system::session_proof::{
    RequestSessionProofProvider, RequestSessionProofRefusal,
};
use switchboard_message_system::wake_tool_port::{AdmittedLocalSession, LocalSessionProofProvider};

#[tokio::test]
async fn a_missing_registrar_leaves_ordinary_proof_and_local_custody_retryable() {
    let registrar = std::sync::Arc::new(std::sync::OnceLock::new());
    let proof = WakeSessionProof::new(std::sync::Arc::downgrade(&registrar));
    let address = workspace_ids::SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        session_id: "custody-session".parse().unwrap(),
    };
    assert_eq!(
        proof.current_proof(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    drop(registrar);
    assert_eq!(
        proof.current_proof(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    assert_eq!(
        proof.current_local_binding(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
}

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

#[tokio::test]
async fn a_retired_interactive_owner_keeps_custody_retryable_instead_of_unadmitted() {
    let interactive = std::sync::Arc::new(std::sync::OnceLock::new());
    let proof = WakeSessionProof::default()
        .with_interactive_sessions(std::sync::Arc::downgrade(&interactive));
    let address = workspace_ids::SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        session_id: "interactive-chat".parse().unwrap(),
    };
    // Configured but not yet installed: startup has not reached it.
    assert_eq!(
        proof.current_proof(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );

    drop(interactive);

    assert_eq!(
        proof.current_proof(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    assert_eq!(
        proof.current_local_binding(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
}

#[tokio::test]
async fn a_retiring_or_absent_proof_owner_keeps_wake_retryable_instead_of_unadmitted() {
    let address = workspace_ids::SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
        session_id: "interactive-chat".parse().unwrap(),
    };
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(address);
    let registrar = std::sync::Arc::new(std::sync::OnceLock::new());
    let interactive = std::sync::Arc::new(std::sync::OnceLock::new());
    let retiring_registrar = WakeSessionProof::new(std::sync::Arc::downgrade(&registrar));
    let retiring_interactive = WakeSessionProof::default()
        .with_interactive_sessions(std::sync::Arc::downgrade(&interactive));
    drop(registrar);
    drop(interactive);

    for proof in [
        retiring_registrar,
        retiring_interactive,
        WakeSessionProof::default(),
    ] {
        assert!(matches!(
            proof.proof_for(&caller).await,
            Err(WakeToolRefusal::NoCentralLink)
        ));
    }
}
