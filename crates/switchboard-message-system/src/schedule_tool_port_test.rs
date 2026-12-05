#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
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
