use super::super::{CentralCommand, real_central_fixture_test::RealCentralFixture};
use super::*;
use central_person_link_client::{
    work_log::PersonDeleteWorkLogTextReply,
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use serde_json::{Value, json};
use std::ffi::OsString;

const ID: &str = "019f0000-0000-7000-8000-00000000e101";
const OP: &str = "019f0000-0000-7000-8000-00000000e102";

fn parse(args: &[&str]) -> Result<ManagementCommand, CentralCommandError> {
    let CentralCommand::Management(command) =
        CentralCommand::parse(args.iter().map(OsString::from).collect())?
    else {
        return Err(CentralCommandError::InvalidInput(
            "expected a management command",
        ));
    };
    Ok(command)
}

#[test]
fn work_log_deletion_requires_explicit_confirmation_and_the_exact_ids() {
    let base = ["work-log", "delete-text", ID, OP];
    for bad in [
        &[][..],
        &["--confirm-permanent-delete=false"],
        &["--confirm-permanent-delete", "false"],
    ] {
        assert!(parse(&[&base[..], bad].concat()).is_err());
    }
    let args = [
        &base[..],
        &[
            "--confirm-permanent-delete",
            "--router-root",
            "state",
            "--json",
        ],
    ]
    .concat();
    let command = parse(&args).unwrap();
    assert!(command.output().json);
    assert_eq!(
        command.fleet().router_root.as_deref(),
        Some(std::path::Path::new("state"))
    );
    let ManagementCommand::WorkLog(WorkLogCommand::DeleteText {
        workspace_id,
        entry_id,
        confirm_permanent_delete,
        ..
    }) = command
    else {
        panic!("expected work-log deletion")
    };
    assert_eq!(workspace_id.as_str(), ID);
    assert_eq!(entry_id.as_str(), OP);
    assert!(confirm_permanent_delete);
}

#[test]
fn schedule_aliases_keep_the_operation_id_and_fleet_target() {
    for (verb, alias) in [("disable", "pause"), ("enable", "resume")] {
        let args = |name| {
            parse(&[
                "schedules",
                name,
                ID,
                "--operation-id",
                OP,
                "--target",
                "fleet.json",
                "--json",
            ])
            .unwrap()
        };
        let command = args(alias);
        assert_eq!(command, args(verb));
        assert_eq!(
            command.fleet().target.as_deref(),
            Some(std::path::Path::new("fleet.json"))
        );
        assert!(command.output().json);
        let ManagementCommand::Schedules(
            SchedulesCommand::Disable(change) | SchedulesCommand::Enable(change),
        ) = command
        else {
            panic!("expected schedule change")
        };
        assert_eq!(change.schedule_id.as_str(), ID);
        assert_eq!(change.operation_id.unwrap().as_str(), OP);
    }
}

#[test]
fn invalid_identifiers_limits_and_unsupported_stop_fail_before_connecting() {
    let bad_id = "019f0000-0000-4000-8000-00000000e102";
    for args in [
        &["schedules", "stop", ID][..],
        &["schedules", "list", "--limit", "0"],
        &["schedules", "list", "--after", bad_id],
        &["schedules", "disable", bad_id],
        &["schedules", "enable", ID, "--operation-id", bad_id],
        &["wakes", "retired", "--limit", "101"],
        &["wakes", "retired", "--after", bad_id],
        &["wakes", "retry", bad_id],
        &["wakes", "discard", ID, "--operation-id", bad_id],
        &[
            "work-log",
            "delete-text",
            ID,
            bad_id,
            "--confirm-permanent-delete",
        ],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn lost_replies_preserve_the_reconciliation_keys_and_exit_eight() {
    for (error, expected) in [
        (
            PersonLinkError::AutomationAnswerLost {
                operation_id: parse_operation_id(OP).unwrap(),
            },
            json!({"error":"answerLost","operationId":OP}),
        ),
        (
            PersonLinkError::WorkLogDeletionAnswerLost {
                workspace_id: ID.parse().unwrap(),
                entry_id: OP.parse().unwrap(),
            },
            json!({"error":"answerLost","workspaceId":ID,"entryId":OP}),
        ),
    ] {
        let mut out = Vec::new();
        let status = output::write_answer(Err(error), true, &mut out).unwrap();
        assert_eq!(
            CentralCommandError::ManagementOutcome(status).outcome_exit_code(),
            Some(8)
        );
        assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), expected);
    }
}

async fn invoke(client: &PersonLinkClient, args: &[&str]) -> (i32, Value) {
    let command = parse(&[args, &["--json"]].concat()).unwrap();
    let mut out = Vec::new();
    let code = run(command, client, &mut out).await.unwrap().code();
    (code, serde_json::from_slice(&out).unwrap())
}

#[tokio::test]
async fn owner_commands_use_the_person_socket_and_preserve_central_refusals() {
    let fixture =
        RealCentralFixture::start(|owner| owner.permissions.push("workspace:joinAny".to_owned()))
            .await;
    let client = fixture.client();
    let (status, page) = invoke(
        &client,
        &["schedules", "list", "--limit", "1", "--after", ID],
    )
    .await;
    assert_eq!(status, 0, "{page}");
    assert_eq!(page["kind"], "answered");
    assert_eq!(page["value"]["kind"], "listed");
    assert_eq!(page["value"]["limit"], 1);
    assert_eq!(page["value"]["afterScheduleId"], ID);
    assert_eq!(page["value"]["schedules"], json!([]));
    let (status, page) = invoke(
        &client,
        &["wakes", "retired", "--limit", "1", "--after", ID],
    )
    .await;
    assert_eq!(status, 0, "{page}");
    assert_eq!(page["deliveries"], json!([]));
    assert_eq!(page["unreadableRecords"], 0);
    for (group, verb, id_field, code) in [
        ("schedules", "pause", "scheduleId", "scheduleNotFound"),
        ("schedules", "resume", "scheduleId", "scheduleNotFound"),
        ("wakes", "retry", "deliveryId", "deliveryNotFound"),
        ("wakes", "discard", "deliveryId", "deliveryNotFound"),
    ] {
        let (status, reply) = invoke(&client, &[group, verb, ID]).await;
        assert_eq!(status, 3, "{reply}");
        assert_eq!(reply["kind"], "failed", "{reply}");
        assert_eq!(reply["value"]["code"], code);
        assert_eq!(reply["value"][id_field], ID);
        let operation = reply["value"]["operationId"].as_str().unwrap();
        assert!(parse_operation_id(operation).is_ok());
        let replay = invoke(&client, &[group, verb, ID, "--operation-id", operation]).await;
        assert_eq!(replay, (status, reply));
    }
    drop(client);
    fixture.close().await;
}

#[tokio::test]
async fn workspace_manager_without_organization_owner_rights_is_refused_automation() {
    let fixture = RealCentralFixture::start(|_| {}).await;
    let mut client = fixture.client();
    let created = client
        .create_workspace(
            WorkspaceCreateName::try_from("Testing".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace } = created else {
        panic!("expected workspace")
    };
    let workspace_id = workspace.workspace_id;
    for args in [
        &["schedules", "list"][..],
        &["schedules", "disable", ID],
        &["schedules", "enable", ID],
        &["wakes", "retired"],
        &["wakes", "retry", ID],
        &["wakes", "discard", ID],
    ] {
        assert_eq!(
            invoke(&client, args).await,
            (
                3,
                json!({"result":"refused","reason":{"kind":"notPermitted"}})
            ),
            "{args:?}"
        );
    }
    let refused = client
        .delete_work_log_text(PersonDeleteWorkLogText {
            workspace_id: workspace_id.clone(),
            entry_id: ID.parse().unwrap(),
            confirm_permanent_delete: false,
        })
        .await
        .unwrap();
    assert_eq!(refused, PersonDeleteWorkLogTextReply::InvalidInput {});
    let (status, answer) = invoke(
        &client,
        &[
            "work-log",
            "delete-text",
            workspace_id.as_str(),
            ID,
            "--confirm-permanent-delete",
        ],
    )
    .await;
    assert_eq!(status, 3);
    assert_eq!(answer, json!({"result":"notFound"}));
    drop(client);
    fixture.close().await;
}
