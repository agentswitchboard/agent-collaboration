#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{ScheduleArguments, ScheduleCall, is_schedule_command};
use clap::Parser;

#[test]
fn schedule_runs_show_uses_the_nested_grammar() {
    let id = "019a0000-0000-7000-8000-000000000001";
    let args =
        ScheduleArguments::try_parse_from(["schedule", "runs", "show", "--run-id", id, "--json"])
            .unwrap();
    assert!(args.json);
    assert!(
        matches!(args.operation.prepare(Some("caller".parse().unwrap())), Ok(ScheduleCall::RunShow(args)) if args.run_id.as_str() == id)
    );
    assert!(is_schedule_command(&["schedule", "--help"].map(Into::into)));
    assert!(!is_schedule_command(
        &["automation", "--help"].map(Into::into)
    ));
}

#[test]
fn create_requires_an_end_and_refuses_a_zero_timeout() {
    let create = [
        "schedule",
        "create",
        "--target",
        r#"{"machineId":"019a0000-0000-7000-8000-000000000001","sessionId":"target"}"#,
        "--thread-ownership",
        "ownThread",
        "--timing",
        r#"{"kind":"interval","seconds":300}"#,
        "--instruction",
        "check",
    ];
    assert!(ScheduleArguments::try_parse_from(create).is_err());
    let invalid = ScheduleArguments::try_parse_from(create.into_iter().chain([
        "--ends-at",
        r#"{"kind":"none"}"#,
        "--run-timeout-seconds",
        "0",
    ]))
    .unwrap();
    assert!(invalid.operation.prepare(None).is_err());
}

#[test]
fn schedule_central_busy_prints_expected_text_json_and_exit_code() {
    let refusal = super::ScheduleToolResult::<super::ScheduleAnswer>::Refused(
        super::ScheduleToolRefusal::CentralBusy,
    );
    assert_eq!(
        super::schedule_answer_text(&refusal),
        "Central is busy. Nothing was sent. Try again."
    );
    assert_eq!(
        serde_json::to_value(&refusal).unwrap(),
        serde_json::json!({"kind": "refused", "value": {"kind": "centralBusy"}})
    );
    assert_eq!(
        super::report_refusal(super::ScheduleToolRefusal::CentralBusy, false, 3),
        3
    );
}
#[test]
fn schedule_queue_and_registration_errors_print_typed_failures() {
    use super::ScheduleToolRefusal as Refusal;
    for (reason, code, text) in [
        (
            Refusal::WaitLineDeadline,
            "waitLineDeadline",
            "queue wait timed out",
        ),
        (Refusal::LinkChanged, "linkChanged", "link changed"),
        (Refusal::RunRetired, "runRetired", "run has retired"),
    ] {
        let refusal = super::ScheduleToolResult::<super::ScheduleAnswer>::Refused(reason.clone());
        assert!(super::schedule_answer_text(&refusal).contains(text));
        assert_eq!(
            serde_json::to_value(&refusal).unwrap(),
            serde_json::json!({"kind":"refused","value":{"kind":code}})
        );
        assert_eq!(super::report_refusal(reason, false, 3), 3);
    }
}
