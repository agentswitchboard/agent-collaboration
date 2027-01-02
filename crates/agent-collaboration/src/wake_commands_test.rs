#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{WakeArguments, WakeCall, is_wake_command};
use clap::Parser;

const WAKE: &str = "019a0000-0000-7000-8000-000000000001";
const OPERATION: &str = "019a0000-0000-7000-8000-000000000002";
const DELIVERY: &str = "019a0000-0000-7000-8000-000000000003";
const TARGET: &str = r#"{"machineId":"019a0000-0000-7000-8000-000000000004","sessionId":"agent"}"#;

#[test]
fn wake_commands_decode_with_global_options() {
    for args in [
        vec![
            "send",
            "--target",
            TARGET,
            "--timing",
            r#"{"kind":"at","at":"2026-11-23T02:00:00Z"}"#,
            "--expiry",
            r#"{"kind":"none"}"#,
            "--text",
            "check the job",
            "--delivery-mode",
            "steer",
            "--on-existing",
            "refuse",
            "--operation-id",
            OPERATION,
        ],
        vec![
            "list",
            "--state",
            "active",
            "--target",
            TARGET,
            "--limit",
            "50",
            "--after-wake-id",
            WAKE,
        ],
        vec!["show", "--wake-id", WAKE],
        vec![
            "cancel",
            "--wake-id",
            WAKE,
            "--operation-id",
            OPERATION,
            "--expected-change-id",
            OPERATION,
        ],
        vec!["pause", "--wake-id", WAKE],
        vec!["resume", "--wake-id", WAKE],
        vec![
            "delivery",
            "list",
            "--wake-id",
            WAKE,
            "--after-delivery-id",
            DELIVERY,
        ],
        vec!["delivery", "show", "--delivery-id", DELIVERY],
        vec!["delivery", "reconcile", "--delivery-id", DELIVERY],
        vec!["delivery", "discard", "--delivery-id", DELIVERY],
        vec!["retry-delivery", "--delivery-id", DELIVERY],
        vec![
            "discard-delivery",
            "--delivery-id",
            DELIVERY,
            "--operation-id",
            OPERATION,
        ],
        vec!["operation", "show", "--operation-id", OPERATION],
        vec![
            "wait-first-fire",
            "--wake-id",
            WAKE,
            "--timeout-seconds",
            "1500",
            "--cursor",
            "last-seen",
        ],
    ] {
        let args = [
            &["wake", "--json"][..],
            &args,
            &["--service-directory", "/tmp/router-fixture"],
        ]
        .concat();
        let parsed = WakeArguments::try_parse_from(args.clone()).unwrap();
        assert!(parsed.json);
        assert!(parsed.service_directory.is_some());
        assert!(
            parsed
                .operation
                .prepare(Some("agent".parse().unwrap()))
                .is_ok(),
            "{args:?}"
        );
    }
}

#[test]
fn wait_preserves_the_maximum_timeout_and_cursor_and_rejects_over_limit() {
    let parse = |timeout| {
        WakeArguments::try_parse_from([
            "wake",
            "wait-first-fire",
            "--wake-id",
            WAKE,
            "--timeout-seconds",
            timeout,
            "--cursor",
            "some-cursor",
        ])
        .unwrap()
        .operation
        .prepare(None)
    };
    assert!(matches!(parse("1500"), Ok(WakeCall::WaitFirstFire(args))
        if args.timeout_seconds.get() == 1500 && args.cursor.as_ref().is_some_and(|cursor| cursor.as_str() == "some-cursor")));
    assert!(parse("1501").is_err());
    assert!(is_wake_command(&["wake", "--help"].map(Into::into)));
    assert!(!is_wake_command(&["schedule", "--help"].map(Into::into)));
}

#[test]
fn wake_central_busy_prints_expected_text_json_and_exit_code() {
    let refusal =
        super::WakeToolResult::<super::WakeAnswer>::Refused(super::WakeToolRefusal::CentralBusy);
    assert_eq!(
        super::wake_answer_text(&refusal),
        "Central is busy. Nothing was sent. Try again."
    );
    assert_eq!(
        serde_json::to_value(&refusal).unwrap(),
        serde_json::json!({"kind": "refused", "value": {"kind": "centralBusy"}})
    );
    assert_eq!(
        super::report_refusal(super::WakeToolRefusal::CentralBusy, false, 3),
        3
    );
}
