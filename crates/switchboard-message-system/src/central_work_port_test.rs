use std::num::NonZeroU64;

use switchboard_central_link::{
    central_call_lane::{CallAdmissionRefusal, CentralCallHandle},
    link_policy::LinkStatus,
};
use switchboard_machine_enrollment::EnrollmentEnd;

use super::{
    CentralWorkNextMove as Move, CentralWorkRefusal, CentralWorkRefusalStatus as Status,
    WorkCallContext,
};
use crate::{
    EnrollmentPair, Generation, MessageSystemObservation, MessageSystemReason as Reason,
    MessageSystemStatus, State,
};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000001";

fn running_context(stored_ending: Option<EnrollmentEnd>) -> WorkCallContext {
    WorkCallContext {
        supervisor: State::Running {
            generation: Generation(NonZeroU64::MIN),
            pair: EnrollmentPair::new(
                ORGANIZATION.parse().unwrap(),
                "https://central.example/".parse().unwrap(),
            )
            .unwrap(),
        },
        lane: Some(CentralCallHandle::default()),
        stored_ending,
        ended_enrollment: None,
        enrollment_store: None,
    }
}

fn connected_link() -> LinkStatus {
    LinkStatus::Connected {
        machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
    }
}

#[test]
fn connected_observation_cannot_mask_a_superseded_or_retiring_gate() {
    for (gate, status, next) in [
        (
            CallAdmissionRefusal::LinkMismatch,
            Status::LinkChanged,
            Move::Wait,
        ),
        (
            CallAdmissionRefusal::RunRetiring,
            Status::LinkChanged,
            Move::Wait,
        ),
    ] {
        let refusal = CentralWorkRefusal::project(&running_context(None), &connected_link(), gate);
        assert_eq!(refusal.status, status);
        assert_eq!(refusal.valid_move(), next);
    }
}

#[test]
fn withdrawn_gate_refuses_despite_connected_observation() {
    let context = running_context(None);
    let link = connected_link();
    let published = MessageSystemObservation::project(&context.supervisor, &link, None);
    assert_eq!(published.status, MessageSystemStatus::Connected);
    let refusal = CentralWorkRefusal::project(&context, &link, CallAdmissionRefusal::Unavailable);
    assert_eq!(
        refusal,
        CentralWorkRefusal {
            status: Status::Connecting,
            reason: Reason::NoReason
        }
    );
    assert_eq!(refusal.valid_move(), Move::Wait);
    assert_eq!(published.status, MessageSystemStatus::Connected);
}

#[test]
fn terminal_gate_projects_pending_then_stored_ending_even_with_connected_link() {
    for (stored_ending, reason) in [
        (None, Reason::EnrollmentEndingPending),
        (Some(EnrollmentEnd::Revoked), Reason::EnrollmentRevoked),
    ] {
        let refusal = CentralWorkRefusal::project(
            &running_context(stored_ending),
            &connected_link(),
            CallAdmissionRefusal::EnrollmentEnded,
        );
        assert_eq!(
            refusal,
            CentralWorkRefusal {
                status: Status::EnrollmentEnded,
                reason
            }
        );
        assert_eq!(refusal.valid_move(), Move::EnrollThisMacAgain);
    }
}

#[test]
fn each_refusal_status_has_its_authorized_move() {
    for (status, next_move) in [
        (Status::Starting, Move::Wait),
        (Status::Connecting, Move::Wait),
        (Status::Registering, Move::Wait),
        (Status::Restarting, Move::Wait),
        (Status::RegistrationFailed, Move::Wait),
        (Status::Fault, Move::Wait),
        (Status::EnrollmentUnreadable, Move::Wait),
        (Status::NotEnrolled, Move::EnrollThisMac),
        (Status::EnrollmentEnded, Move::EnrollThisMacAgain),
        (Status::EnrollmentMismatch, Move::EnrollThisMacAgain),
        (Status::RunRetired, Move::NoneForThisRun),
        (Status::Stopping, Move::NoneForThisRun),
        (Status::Stopped, Move::NoneForThisRun),
    ] {
        assert_eq!(
            CentralWorkRefusal {
                status,
                reason: Reason::NoReason
            }
            .valid_move(),
            next_move
        );
    }
}

#[test]
fn durable_enrollment_fallback_allowed_until_authoritative_denial() {
    use tokio::sync::watch;

    let (_, link_rx) = watch::channel(LinkStatus::Connecting);
    let connecting_context = WorkCallContext {
        supervisor: State::Observing {
            phase: crate::ObservationPhase::Polling(crate::FrontRefusal::AwaitingFirstRead),
        },
        lane: None,
        stored_ending: None,
        ended_enrollment: None,
        enrollment_store: None,
    };
    let (ctx_tx, ctx_rx) = watch::channel(connecting_context);
    let port = super::CentralWorkPort::new(ctx_rx, link_rx);
    assert!(port.allows_durable_enrollment_fallback());

    ctx_tx.send_replace(WorkCallContext {
        supervisor: State::Observing {
            phase: crate::ObservationPhase::Polling(crate::FrontRefusal::NotEnrolled),
        },
        lane: None,
        stored_ending: None,
        ended_enrollment: None,
        enrollment_store: None,
    });
    assert!(!port.allows_durable_enrollment_fallback());

    ctx_tx.send_replace(running_context(Some(EnrollmentEnd::Revoked)));
    assert!(!port.allows_durable_enrollment_fallback());

    ctx_tx.send_replace(running_context(None));
    assert!(port.allows_durable_enrollment_fallback());
}

#[tokio::test]
async fn link_watcher_tracks_admission_on_a_live_lane_without_status_or_context_changes() {
    use futures_util::FutureExt;
    use router_clock::ManualClock;
    use std::sync::Arc;
    use tokio::sync::watch;

    let context = running_context(None);
    let lane = context.lane.clone().unwrap();
    let (_context_tx, context_rx) = watch::channel(context);
    let (_link_tx, link_rx) = watch::channel(connected_link());
    let port = super::CentralWorkPort::new(context_rx, link_rx);
    let mut changes = port.subscribe_registered_link();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let enrollment = super::WorkLinkEnrollment {
        machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000003"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    assert!(port.registered_link().is_err());
    assert!(changes.changed().now_or_never().is_none());

    let mut reconnects = port.subscribe_registered_link();
    let first = lane
        .open_fresh_link_for_test(clock.clone(), enrollment.clone())
        .expect("initial attempt");
    assert!(matches!(changes.changed().now_or_never(), Some(Ok(()))));
    let link = port.registered_link().unwrap();
    assert_eq!(link.connection(), &first);
    let permit = reconnects.next_reconnect().await.unwrap();
    assert_eq!(permit.link(), &link);
    assert!(reconnects.next_reconnect().now_or_never().is_none());
    port.request_retirement(&link);
    assert!(matches!(changes.changed().now_or_never(), Some(Ok(()))));
    assert!(port.registered_link().is_err());
    port.request_retirement(&link);
    lane.retire_for_test(&first);
    assert!(changes.changed().now_or_never().is_none());

    let second = lane
        .open_fresh_link_for_test(clock, enrollment)
        .expect("replacement attempt");
    assert!(matches!(changes.changed().now_or_never(), Some(Ok(()))));
    port.request_retirement(&link);
    assert!(changes.changed().now_or_never().is_none());
    assert_eq!(port.registered_link().unwrap().connection(), &second);
    let next = reconnects.next_reconnect().await.unwrap();
    assert_eq!(next.link().connection(), &second);
    assert!(reconnects.next_reconnect().now_or_never().is_none());
    let outcome = port
        .catch_up::<central_link_protocol::session_lifecycle_rpc::ListClosedMachineSessionsRpc>(
            &permit,
            link.enrollment().organization_id.clone(),
            serde_json::from_value(serde_json::json!({"limit":1})).unwrap(),
            std::time::Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(outcome,super::CentralWorkOutcome::RefusedByLink(reason) if reason.status == Status::LinkChanged)
    );
    lane.retire_for_test(&second);
    assert!(matches!(changes.changed().now_or_never(), Some(Ok(()))));
    assert!(port.registered_link().is_err());
    assert!(changes.changed().now_or_never().is_none());
    assert!(!port.context.has_changed().unwrap());
    assert!(!port.link.has_changed().unwrap());
}

#[tokio::test]
async fn link_watcher_survives_lane_drop_and_attaches_to_each_replacement() {
    use futures_util::FutureExt;
    use tokio::sync::watch;

    let (context, context_rx) = watch::channel(running_context(None));
    let (link, link_rx) = watch::channel(LinkStatus::Connecting);
    let port = super::CentralWorkPort::new(context_rx, link_rx);
    let mut changes = port.subscribe_registered_link();
    assert!(changes.changed().now_or_never().is_none());
    link.send_replace(connected_link());
    assert!(matches!(changes.changed().now_or_never(), Some(Ok(()))));

    for _ in 0..2 {
        // Drop the only owner of the old lane. Its closure and the new context
        // are both ready; the watcher drains the lane first.
        drop(context.send_replace(running_context(None)));
        assert!(
            matches!(changes.changed().now_or_never(), Some(Ok(()))),
            "old lane drop"
        );
        assert!(
            matches!(changes.changed().now_or_never(), Some(Ok(()))),
            "replacement context"
        );
        assert!(changes.changed().now_or_never().is_none());
    }
    drop(context);
    assert!(matches!(changes.changed().now_or_never(), Some(Err(_))));
}

#[test]
fn retired_run_remains_terminal_when_the_gate_is_unavailable() {
    let refusal = CentralWorkRefusal::project(
        &running_context(None),
        &LinkStatus::RunRetired,
        CallAdmissionRefusal::Unavailable,
    );
    assert_eq!(refusal.status, Status::RunRetired);
    assert_eq!(refusal.valid_move(), Move::NoneForThisRun);
}
