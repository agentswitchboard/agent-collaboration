//! `notice cadence-set`: the board-notice cadence tool's command-line form, through the real
//! binary over a served socket. It reaches the coordination endpoint, sends one
//! SetNoticeCadence for the admitted caller, and answers as the tool does.
use std::{os::unix::fs::PermissionsExt, sync::Arc};

use collaboration_client::central_tool_port::{
    CentralMailOperation, CentralMailRequest, CentralSubmission, CentralToolPayload, RemovedField,
};
use collaboration_client::switchboard_coordination_ports::message_tools::SessionRef;
use collaboration_client::switchboard_coordination_ports::notice_tools::NoticeCadence;
use collaboration_client::switchboard_workspace_ports::link_tool_result::LinkToolOutput;
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture, FakeCentralToolPort, ScriptedCentralOutcome,
    collaboration_application::{
        link_tool_operations::LinkToolOperations, message_operations::V0MessageAdmission,
    },
};
use serde_json::{Value, json};

use super::served_link_commands::{MACHINE, OneKnownSession, READER, run_cli};

const REQUEST: &str = "019a0000-0000-7000-8000-0000000000c1";

#[expect(
    clippy::unwrap_used,
    reason = "each sample is a literal of Central's schema"
)]
fn central_mail_answer(result: &Value) -> CentralSubmission {
    CentralSubmission::Answered(
        serde_json::from_value(json!({"kind":"mail","reply":result})).unwrap(),
    )
}

fn mail(result: &Value) -> ScriptedCentralOutcome {
    Ok(central_mail_answer(result))
}

#[tokio::test]
async fn cli_notice_cadence_set_sends_one_set_notice_cadence_and_answers_as_the_tool_does() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let done = json!({"kind":"done","value":{"kind":"noticeCadenceSet","cadence":"m55"}});
    let refused = json!({"kind":"refused","value":{"kind":"notSession"}});
    let port = Arc::new(FakeCentralToolPort::answering([
        mail(&done),
        mail(&done),
        mail(&refused),
    ]));
    let link_tools = LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        port.clone(),
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );
    let application = ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000331",
        "00000000-0000-4000-8000-000000000332",
    )
    .unwrap()
    .build()
    .with_link_tools(link_tools);
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();
    let path = directory.path();
    let command = [
        "notice",
        "cadence-set",
        "--cadence",
        "m55",
        "--request-id",
        REQUEST,
    ];
    let json_command = [&command[..], &["--json"]].concat();

    // Act
    let text = run_cli(path, READER, &command).await;
    let done_json = run_cli(path, READER, &json_command).await;
    let refused_json = run_cli(path, READER, &json_command).await;
    let unknown = run_cli(path, "someone-else", &json_command).await;
    let removed = run_cli(
        path,
        READER,
        &[&command[..], &["--acting-for", "--json"]].concat(),
    )
    .await;
    let bad_cadence = run_cli(
        path,
        READER,
        &["notice", "cadence-set", "--cadence", "m30", "--json"],
    )
    .await;
    let help = run_cli(path, READER, &["notice", "--help"]).await;

    // Assert
    assert_eq!(text.0, Some(0));
    assert_eq!(
        String::from_utf8(text.1).unwrap(),
        "Notice cadence set: m55. Central writes your board notices every 55 minutes.\n"
    );
    assert_eq!(done_json.0, Some(0));
    let schemas = collaboration_client::protocol::protocol_type_schemas().unwrap();
    let done_json: Value = serde_json::from_slice(&done_json.1).unwrap();
    assert!(
        schemas
            .get("LinkToolOutput")
            .is_some_and(|schema| jsonschema::is_valid(schema, &done_json)),
        "{done_json}"
    );
    assert_eq!(
        done_json["result"],
        json!({"state":"answered","reply":{"kind":"mail","reply":done}})
    );
    assert_eq!(refused_json.0, Some(3));
    let refused_json: LinkToolOutput = serde_json::from_slice(&refused_json.1).unwrap();
    assert_eq!(
        serde_json::to_value(&refused_json.result).unwrap(),
        json!({"state":"answered","reply":{"kind":"mail","reply":refused}})
    );
    assert_eq!(unknown.0, Some(3));
    let unknown: LinkToolOutput = serde_json::from_slice(&unknown.1).unwrap();
    assert_eq!(
        serde_json::to_value(&unknown.result).unwrap(),
        json!({"state":"refused","code":{"kind":"caller","reason":"unknownSession"}})
    );
    assert_eq!(removed.0, Some(3));
    assert_eq!(
        serde_json::from_slice::<Value>(&removed.1).unwrap(),
        serde_json::to_value(LinkToolOutput::removed_input(RemovedField::ActingFor)).unwrap()
    );
    assert_eq!(
        bad_cadence.0,
        Some(2),
        "an unknown cadence is a usage error"
    );
    assert_eq!(help.0, Some(0));
    assert!(
        String::from_utf8(help.1).unwrap().contains("cadence-set"),
        "the group's help lists its command"
    );
    let caller = SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: READER.parse().unwrap(),
    };
    let payload = CentralToolPayload::Mail(CentralMailRequest {
        request_id: REQUEST.parse().unwrap(),
        operation: CentralMailOperation::SetNoticeCadence {
            cadence: NoticeCadence::M55,
        },
    });
    assert_eq!(
        port.submitted(),
        vec![(caller, payload); 3],
        "only the three admitted calls reached Central"
    );
    api.stop().await.unwrap();
}
