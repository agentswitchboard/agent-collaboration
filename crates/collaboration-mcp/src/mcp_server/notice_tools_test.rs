//! `notice_cadence_set` over MCP: served on the coordination endpoint only, a success only for
//! Central's done answer, and removed, unknown or bad input refused before Central.
use std::sync::Arc;

use central_tool_port::{
    CentralMailOperation, CentralMailRequest, CentralSubmission, CentralToolPayload, LinkRefusal,
    MessageFrontRefusal,
};
use collaboration_protocol::McpEndpoint;
use collaboration_service::FakeCentralToolPort;
use serde_json::{Value, json};
use switchboard_coordination_ports::notice_tools::NoticeCadence;

use crate::mcp_server::link_tools::test_fixture::{
    READER, admitted_reader, serve, text_of, with, without,
};
use crate::mcp_server::{endpoint_serving, endpoint_tool_names};

const TOOL: &str = "notice_cadence_set";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000190";

fn args() -> Value {
    json!({"callerSessionId": READER, "cadence": "m25", "requestId": REQUEST})
}

fn mail(result: &Value) -> Value {
    json!({"kind":"mail","reply":result})
}

fn central_mail_answer(result: &Value) -> CentralSubmission {
    CentralSubmission::Answered(serde_json::from_value(mail(result)).unwrap())
}

fn answered(result: &Value) -> Result<CentralSubmission, LinkRefusal> {
    Ok(central_mail_answer(result))
}

#[test]
fn notice_cadence_set_is_served_on_the_coordination_endpoint_and_nowhere_else() {
    assert_eq!(endpoint_serving(TOOL), Some(McpEndpoint::Coordination));
    assert!(endpoint_tool_names(McpEndpoint::Coordination).contains(&TOOL.to_owned()));
    assert!(!endpoint_tool_names(McpEndpoint::Workspace).contains(&TOOL.to_owned()));
    assert!(!endpoint_tool_names(McpEndpoint::Session).contains(&TOOL.to_owned()));
}

#[tokio::test]
async fn notice_cadence_set_is_a_success_only_for_central_s_done_answer() {
    // Arrange
    let done = json!({"kind":"done","value":{"kind":"noticeCadenceSet","cadence":"m25"}});
    let refused = json!({"kind":"refused","value":{"kind":"notSession"}});
    let failing = [
        (
            json!({"state":"answered","reply":mail(&refused)}),
            answered(&refused),
        ),
        (
            json!({"state":"uncertain","requestId":REQUEST}),
            Ok(CentralSubmission::Uncertain {
                request_id: REQUEST.parse().unwrap(),
            }),
        ),
        (
            json!({"state":"refused","code":{"kind":"routerNotReady","state":"starting"}}),
            Err(LinkRefusal::RouterNotReady {
                state: MessageFrontRefusal::Starting,
            }),
        ),
    ];
    let port = Arc::new(FakeCentralToolPort::answering(
        std::iter::once(answered(&done)).chain(failing.iter().map(|(_, outcome)| outcome.clone())),
    ));
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;

    // Act
    let success = served.call_tool(TOOL, args()).await;
    let mut errors = Vec::new();
    for _ in &failing {
        errors.push(served.call_tool(TOOL, args()).await);
    }

    // Assert
    let text = "Notice cadence set: m25. Central writes your board notices every 25 minutes.";
    assert_ne!(success.is_error, Some(true), "{success:?}");
    assert_eq!(
        success.structured_content,
        Some(json!({"result":{"state":"answered","reply":mail(&done)},"text":text}))
    );
    assert_eq!(text_of(&success), text);
    for ((expected, _), error) in failing.iter().zip(errors) {
        assert_eq!(error.is_error, Some(true), "{expected}");
        let structured = error.structured_content.clone().unwrap();
        assert_eq!(structured["result"], *expected);
        assert_eq!(text_of(&error), structured["text"].as_str().unwrap());
    }
    let payload = CentralToolPayload::Mail(CentralMailRequest {
        request_id: REQUEST.parse().unwrap(),
        operation: CentralMailOperation::SetNoticeCadence {
            cadence: NoticeCadence::M25,
        },
    });
    assert_eq!(
        port.submitted(),
        vec![(admitted_reader(), payload); failing.len() + 1]
    );
    served.stop().await;
}

#[tokio::test]
async fn notice_cadence_set_refuses_removed_invalid_and_unadmitted_input_before_central() {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;
    let base = args();
    let cases = [
        (
            with(&base, "protocolVersion", json!(1)),
            json!({"kind":"removedInput","field":"protocolVersion"}),
        ),
        (
            with(&base, "actingFor", json!("human:owner")),
            json!({"kind":"removedInput","field":"actingFor"}),
        ),
        (
            with(&base, "cadence", json!("m30")),
            json!({"kind":"invalidArguments"}),
        ),
        (
            without(&base, "cadence"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(
                &base,
                "workspaceId",
                json!("019a0000-0000-7000-8000-000000000062"),
            ),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(
                &base,
                "requestId",
                json!("00000000-0000-4000-8000-000000000002"),
            ),
            json!({"kind":"invalidArguments"}),
        ),
        (
            without(&base, "callerSessionId"),
            json!({"kind":"invalidArguments"}),
        ),
        (
            with(&base, "callerSessionId", json!("someone-else")),
            json!({"kind":"caller","reason":"unknownSession"}),
        ),
    ];

    for (input, code) in cases {
        // Act
        let result = served.call_tool(TOOL, input).await;

        // Assert
        assert_eq!(result.is_error, Some(true), "{code}");
        let structured = result.structured_content.clone().unwrap();
        assert_eq!(structured["result"], json!({"state":"refused","code":code}));
        assert_eq!(text_of(&result), structured["text"].as_str().unwrap());
    }
    assert!(
        port.submitted().is_empty(),
        "no refused input reaches Central"
    );
    served.stop().await;
}
