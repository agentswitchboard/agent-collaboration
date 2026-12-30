#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use router_clock::ClockNow as _;
use switchboard_coordination_ports::schedule_tools::OperationId;

#[test]
fn separates_lost_write_recovery_from_rejected_or_malformed_calls() {
    let operation_id =
        OperationId::try_from("019a0000-0000-7000-8000-000000000003".to_owned()).unwrap();
    let lost = LostAnswer::Write { operation_id };
    assert_eq!(
        schedule_reply(
            CentralWorkOutcome::AnswerLost(CallEnding::Deadline),
            lost.clone()
        ),
        Err(ScheduleToolRefusal::AnswerLost(lost)),
    );
    assert_eq!(
        schedule_reply(
            CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame),
            LostAnswer::Read {}
        ),
        Err(ScheduleToolRefusal::UnexpectedReply),
    );
    assert_eq!(
        schedule_reply(
            CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted),
            LostAnswer::Read {}
        ),
        Err(ScheduleToolRefusal::NoCentralLink),
    );
}

#[test]
fn a_dropped_driver_preserves_the_id_of_a_write_that_may_have_left() {
    let operation_id =
        OperationId::try_from("019a0000-0000-7000-8000-000000000003".to_owned()).unwrap();
    let lost = LostAnswer::Write { operation_id };
    assert_eq!(
        schedule_reply(
            CentralWorkOutcome::AnswerLost(CallEnding::DriverDropped),
            lost.clone()
        ),
        Err(ScheduleToolRefusal::AnswerLost(lost)),
    );
}

#[test]
fn a_proof_owner_that_cannot_answer_keeps_schedule_retryable() {
    assert_eq!(
        schedule_proof_refusal(WakeToolRefusal::NoCentralLink),
        ScheduleToolRefusal::NoCentralLink
    );
    assert_eq!(
        schedule_proof_refusal(WakeToolRefusal::TransportUnavailable),
        ScheduleToolRefusal::TransportUnavailable
    );
}

#[test]
fn schedule_deadline_leaves_five_seconds_for_the_client() {
    let clock = router_clock::ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    clock.advance(Duration::from_secs(17)).unwrap();
    let now = clock.monotonic_now();
    let deadline = schedule_deadline(&clock);
    assert_eq!(deadline, now.after(Duration::from_secs(25)));
    assert!(deadline < now.after(Duration::from_secs(30)));
}

struct StalledProof;

impl LocalSessionProofProvider for StalledProof {
    fn proof_for<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
    ) -> crate::wake_tool_port::WakeOperationFuture<
        'call,
        Option<crate::wake_tool_port::LocalSessionCentralProof>,
    > {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn schedule_proof_wait_spends_the_same_budget_as_the_link() {
    use crate::central_work_port::WorkCallContext;
    use std::task::{Context, Poll, Waker};
    use switchboard_central_link::link_policy::LinkStatus;
    use tokio::sync::watch;

    let clock = Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ));
    let context = WorkCallContext {
        supervisor: crate::State::Closed,
        lane: None,
        stored_ending: None,
        ended_enrollment: None,
        enrollment_store: None,
    };
    let link = CentralWorkPort::new(
        watch::channel(context).1,
        watch::channel(LinkStatus::Connecting).1,
    );
    let coordinator = ScheduleCoordinator::new(link, Arc::new(StalledProof), clock.clone());
    let caller = AdmittedLocalSession::admitted_by_local_session_directory(
        switchboard_coordination_ports::schedule_tools::SessionRef {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            session_id: "schedule-caller".parse().unwrap(),
        },
    );
    let mut run = coordinator.run(
        &caller,
        ScheduleOperation::RunsList {
            schedule_id: None,
            state: None,
            limit: Default::default(),
            after_run_id: None,
        },
    );
    let mut context = Context::from_waker(Waker::noop());
    assert!(run.as_mut().poll(&mut context).is_pending());
    clock.advance(Duration::from_secs(24)).unwrap();
    assert!(run.as_mut().poll(&mut context).is_pending());
    clock.advance(Duration::from_secs(1)).unwrap();
    assert!(matches!(
        run.as_mut().poll(&mut context),
        Poll::Ready(Err(ScheduleToolRefusal::TransportUnavailable))
    ));
}

#[test]
fn schedule_lane_full_maps_to_central_busy() {
    assert_eq!(
        schedule_reply(
            CentralWorkOutcome::NotReached(CallNotReached::LaneFull),
            LostAnswer::Read {},
        ),
        Err(ScheduleToolRefusal::CentralBusy)
    );
}
#[test]
fn schedule_preserves_queue_and_gate_refusals() {
    let refused = |status| {
        CentralWorkOutcome::RefusedByLink(crate::CentralWorkRefusal {
            status,
            reason: crate::MessageSystemReason::NoReason,
        })
    };
    for (outcome, expected) in [
        (
            CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline),
            ScheduleToolRefusal::WaitLineDeadline,
        ),
        (
            refused(crate::CentralWorkRefusalStatus::LinkChanged),
            ScheduleToolRefusal::LinkChanged,
        ),
        (
            refused(crate::CentralWorkRefusalStatus::RunRetired),
            ScheduleToolRefusal::RunRetired,
        ),
    ] {
        assert_eq!(schedule_reply(outcome, LostAnswer::Read {}), Err(expected));
    }
}
