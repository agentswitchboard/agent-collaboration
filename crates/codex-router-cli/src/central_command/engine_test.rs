use super::super::{CentralCommand, machines, real_central_fixture_test::RealCentralFixture};
use super::*;
use central_link_protocol::LinkCallRefusal;
use serde_json::{Value, json};
use std::ffi::OsString;

const ID: &str = "019f0000-0000-7000-8000-00000000e191";
const OP: &str = "019f0000-0000-7000-8000-00000000e192";

fn parse(args: &[&str]) -> Result<CentralCommand, CentralCommandError> {
    CentralCommand::parse(args.iter().map(OsString::from).collect())
}

#[test]
fn repair_and_removal_reject_bad_ids_and_page_limits() {
    let invalid = "019f0000-0000-4000-8000-00000000e191";
    for args in [
        &["engine", "retired", "--limit", "0"][..],
        &["engine", "retired", "--limit", "101"],
        &["engine", "retired", "--after", invalid],
        &["engine", "retry", invalid],
        &["engine", "discard", ID, "--operation-id", invalid],
        &["machine", "remove", invalid],
        &["machine", "remove", ID, "--operation-id", invalid],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn older_central_unknown_call_is_a_definitive_error_without_retry_guidance() {
    let mut output = Vec::new();
    let error = write_answer(
        false,
        Some(("retry", ID.parse().unwrap())),
        Err(PersonLinkError::CallRefused(LinkCallRefusal::UnknownCall)),
        &mut output,
    )
    .unwrap_err();

    assert!(matches!(
        error,
        CentralCommandError::PersonLink(PersonLinkError::CallRefused(LinkCallRefusal::UnknownCall))
    ));
    assert_eq!(error.outcome_exit_code(), None);
    assert!(output.is_empty());
}

#[test]
fn unknown_outcomes_preserve_replay_arguments_and_exit_eight() {
    let id = ID.parse().unwrap();
    for json_output in [false, true] {
        for action in ["retry", "discard", "remove"] {
            let mut output = Vec::new();
            let operation_id = OP.parse().unwrap();
            let (code, command) = if action == "remove" {
                let result = machines::write_removal(
                    ID,
                    json_output,
                    Err(PersonLinkError::MachineRevocationAnswerLost { operation_id }),
                    &mut output,
                )
                .unwrap();
                (
                    CentralCommandError::MachineRemoveOutcome(result).outcome_exit_code(),
                    format!("machine remove {ID}"),
                )
            } else {
                let result = write_answer(
                    json_output,
                    Some((action, id)),
                    Err(PersonLinkError::EngineRepairAnswerLost { operation_id }),
                    &mut output,
                )
                .unwrap();
                (
                    CentralCommandError::EngineRepairOutcome(result).outcome_exit_code(),
                    format!("engine {action} {ID}"),
                )
            };
            assert_eq!(code, Some(8));
            if json_output {
                assert_eq!(
                    serde_json::from_slice::<Value>(&output).unwrap(),
                    json!({"error":"answerLost","operationId":OP})
                );
            } else {
                assert!(String::from_utf8(output).unwrap().contains(&format!(
                    "codex-router central {command} --operation-id {OP}"
                )));
            }
        }
    }
}

#[tokio::test]
async fn engine_commands_use_the_person_socket_and_distinguish_conflicting_replays() {
    let fixture = RealCentralFixture::start(|person| {
        person
            .permissions
            .push("organization:repairWork".to_owned())
    })
    .await;
    let mut client = fixture.client();
    for (args, code, expected) in [
        (&["engine", "health", "--json"][..], 0, "health"),
        (
            &["engine", "retired", "--limit", "1", "--after", ID, "--json"],
            0,
            "retired",
        ),
        (
            &["engine", "retry", ID, "--operation-id", OP, "--json"],
            3,
            "notFound",
        ),
        (
            &["engine", "discard", ID, "--operation-id", OP, "--json"],
            3,
            "conflict",
        ),
    ] {
        let CentralCommand::Engine(command) = parse(args).unwrap() else {
            panic!("engine command")
        };
        let mut buf = Vec::new();
        assert_eq!(
            run(command, &mut client, &mut buf).await.unwrap().code(),
            code
        );
        let body: Value = serde_json::from_slice(&buf).unwrap();
        if code == 0 {
            assert_eq!(body["result"], expected);
        } else {
            assert_eq!(body, json!({"result":"refused","reason":{"kind":expected}}));
        }
    }
    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn machine_remove_same_audit_key_reports_only_current_state() {
    let fixture = RealCentralFixture::start(|person| {
        person
            .permissions
            .extend(["machine:revoke", "workspace:discover"].map(str::to_owned));
    })
    .await;
    let mut client = fixture.client();
    let enrollment = client
        .list_machines(central_person_link_client::machines::OrganizationMachineStateFilter::Active)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("the owner sees the enrolled fixture machine")
        .enrollment_id;
    for (id, code, expected) in [
        (enrollment.as_str(), 0, "revoked."),
        (enrollment.as_str(), 0, "is ended (no longer active)."),
        (ID, 3, "was not found."),
    ] {
        let CentralCommand::MachineRemove(arguments) =
            parse(&["machine", "remove", id, "--operation-id", OP]).unwrap()
        else {
            panic!("remove command")
        };
        let mut buf = Vec::new();
        assert_eq!(
            machines::remove(arguments, &mut client, &mut buf)
                .await
                .unwrap()
                .code(),
            code
        );
        assert!(
            String::from_utf8(buf)
                .unwrap()
                .starts_with(&format!("Machine enrollment {id} {expected}"))
        );
    }
    drop(client);
    fixture.close().await;
}
