#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The real CLI carries the harness caller to the served coordination endpoint.

use super::served_link_commands::{MACHINE, OneKnownSession, READER, run_cli};
use collaboration_client::switchboard_coordination_ports::schedule_tools::{
    AdmittedLocalSession, ScheduleAnswer, ScheduleCoordinationPort, ScheduleOperation,
    ScheduleOperationFuture, ScheduleToolRefusal, ScheduleToolResult,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::{
        message_operations::V0MessageAdmission, schedule_operations::ScheduleOperations,
    },
};
use std::{future::ready, os::unix::fs::PermissionsExt, sync::Arc};

struct ScheduleFixture;

impl ScheduleCoordinationPort for ScheduleFixture {
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> ScheduleOperationFuture<'call, ScheduleAnswer> {
        assert_eq!(caller.address().session_id.as_str(), READER);
        assert_eq!(caller.address().machine_id.as_str(), MACHINE);
        let answer = match operation {
            ScheduleOperation::List {
                limit,
                after_schedule_id,
                ..
            } => Ok(ScheduleAnswer::Listed {
                limit,
                after_schedule_id,
                schedules: vec![],
                next_after_schedule_id: None,
            }),
            ScheduleOperation::RunsList {
                limit,
                after_run_id,
                ..
            } => Ok(ScheduleAnswer::RunsListed {
                limit,
                after_run_id,
                runs: vec![],
                next_after_run_id: None,
            }),
            ScheduleOperation::CreateInstruction { .. }
            | ScheduleOperation::UpdateInstructionTemplate { .. }
            | ScheduleOperation::ShowInstruction { .. }
            | ScheduleOperation::ListInstructions { .. }
            | ScheduleOperation::ListInstructionRevisions { .. }
            | ScheduleOperation::Export { .. }
            | ScheduleOperation::Import { .. }
            | ScheduleOperation::Create { .. }
            | ScheduleOperation::Show { .. }
            | ScheduleOperation::UpdateInstruction { .. }
            | ScheduleOperation::UpdateTiming { .. }
            | ScheduleOperation::UpdateTimeout { .. }
            | ScheduleOperation::Disable { .. }
            | ScheduleOperation::Enable { .. }
            | ScheduleOperation::RunShow { .. } => Err(ScheduleToolRefusal::UnexpectedReply),
        };
        Box::pin(ready(answer))
    }
}

#[tokio::test]
async fn schedule_and_run_lists_reach_coordination_with_the_harness_caller() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let application = ApplicationFixture::new(
        "019a0000-0000-7000-8000-000000000503",
        "019a0000-0000-7000-8000-000000000504",
    )
    .unwrap()
    .build()
    .with_schedules(ScheduleOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        Arc::new(ScheduleFixture),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-23T02:00:00Z".parse().unwrap(),
        )),
    ));
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();
    for (arguments, kind) in [
        (
            &["schedule", "list", "--limit", "1", "--json"][..],
            "listed",
        ),
        (
            &["schedule", "runs", "list", "--limit", "1", "--json"][..],
            "runsListed",
        ),
    ] {
        let (exit, output) = run_cli(directory.path(), READER, arguments).await;
        assert_eq!(exit, Some(0), "{output:?}");
        let result = serde_json::from_slice::<ScheduleToolResult<ScheduleAnswer>>(&output).unwrap();
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["kind"], "returned");
        assert_eq!(value["value"]["kind"], kind);
        assert_eq!(value["value"]["limit"], 1);
    }
    let (exit, output) =
        run_cli(directory.path(), "unknown", &["schedule", "list", "--json"]).await;
    assert_eq!(exit, Some(3), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"kind":"refused","value":{"kind":"caller","reason":"unknownSession"}})
    );
    api.stop().await.unwrap();
}

#[test]
fn malformed_schedule_arguments_do_not_echo_the_instruction() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "schedule",
            "create",
            "--instruction",
            "private instruction",
            "--limit",
            "invalid",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("private instruction"));
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["value"]["kind"], "invalidArguments");
}
