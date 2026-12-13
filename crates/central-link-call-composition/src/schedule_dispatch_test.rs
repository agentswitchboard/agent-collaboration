#![forbid(unsafe_code)]

use super::ScheduleLinkCall;
use central_link_protocol::schedule_rpc::{
    ReportScheduleRunOutcome, ScheduleRunOutcome, ScheduleSessionCall,
};
use fleet_identity_protocol::SessionSecret;
use serde_json::json;
use workspace_model::s4b_schedule_wire::StartAttempt;

#[test]
fn schedule_alarm_publication_depends_on_due_row_mutation() {
    let command = |input| {
        ScheduleLinkCall::Command(ScheduleSessionCall {
            session_id: "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap(),
            secret: SessionSecret::from_bytes(&[0; 32]),
            input: serde_json::from_value(input).unwrap(),
        })
    };
    let read = command(json!({"kind":"runsList"}));
    let create = command(json!({
        "kind":"create", "operationId":"019abcde-f001-7a23-8b45-6789abcdef21",
        "target":{"machineId":"019abcde-f001-7a23-8b45-6789abcdef22","sessionId":"target"},
        "threadOwnership":"existingSession","timing":{"kind":"at","at":"2030-01-01T00:00:00.000Z"},
        "endsAt":{"kind":"none"}, "instruction":"Check progress"
    }));
    let report = ScheduleLinkCall::Report(ReportScheduleRunOutcome {
        run_id: "019abcde-f001-7a23-8b45-6789abcdef23"
            .to_owned()
            .try_into()
            .unwrap(),
        attempt: StartAttempt::AT_MARK,
        outcome: ScheduleRunOutcome::TurnFinished {},
    });

    assert!(!read.alarm_publication().publishes_with_commit());
    assert!(create.alarm_publication().publishes_with_commit());
    assert!(report.alarm_publication().publishes_with_commit());
}
