#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;

const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000002";
const OTHER_MACHINE: &str = "019a0000-0000-7000-8000-000000000003";
const RUN: &str = "019a0000-0000-7000-8000-000000000004";
const SCHEDULE: &str = "019a0000-0000-7000-8000-000000000005";

#[tokio::test]
async fn only_the_addressed_mac_gets_the_start_and_correlated_receipt() {
    let this_mac = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let start = StartScheduleRun {
        run_id: RUN.to_owned().try_into().unwrap(),
        schedule_id: SCHEDULE.parse().unwrap(),
        attempt: 1.try_into().unwrap(),
        due_at: "2026-12-03T17:00:00Z".parse().unwrap(),
        machine_id: this_mac.machine_id.clone(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "scheduled prompt".to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
    };
    let mut envelope = start_schedule_run_envelope(this_mac.organization_id.clone(), start.clone());
    envelope.body.machine_id = OTHER_MACHINE.parse().unwrap();
    assert_eq!(
        validate_start(&this_mac, MacCall::StartScheduleRun(envelope.clone())).await,
        Err(LinkCallRefusal::WrongTarget),
    );
    envelope.body.machine_id = this_mac.machine_id.clone();
    let (checked, receipt) = validate_start(&this_mac, MacCall::StartScheduleRun(envelope))
        .await
        .unwrap();
    assert_eq!(checked, start);
    assert!(matches!(receipt, MacCallReply::StartScheduleRun(reply)
        if reply.target == this_mac && reply.body.run_id == start.run_id && reply.body.attempt == start.attempt));
}

#[test]
fn retries_a_temporary_loss_and_stops_on_every_checked_report_disposition() {
    use central_link_protocol::schedule_rpc::{ScheduleRunReportKind, ScheduleRunReportReply};
    assert!(retry_report(CentralWorkOutcome::AnswerLost(
        CallEnding::TransportLost
    )));
    assert!(retry_report(CentralWorkOutcome::NotReached(
        CallNotReached::Ended(CallEnding::Deadline)
    )));
    assert!(!retry_report(CentralWorkOutcome::RefusedByCentral(
        LinkCallRefusal::NotPermitted
    )));
    for result in [
        ScheduleRunReportResult::Recorded {},
        ScheduleRunReportResult::AlreadyRecorded {},
        ScheduleRunReportResult::StaleAttempt {},
        ScheduleRunReportResult::UnknownRun {},
    ] {
        assert!(!retry_report(CentralWorkOutcome::Answered(
            ScheduleRunReportReply {
                run_id: RUN.to_owned().try_into().unwrap(),
                attempt: StartAttempt::AT_MARK,
                report_kind: ScheduleRunReportKind::TurnAccepted,
                result,
            }
        )));
    }
}
