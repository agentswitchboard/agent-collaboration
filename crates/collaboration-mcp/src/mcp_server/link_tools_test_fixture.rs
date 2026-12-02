//! What every Central-backed tool's MCP test shares: one admitted caller, a served API over a
//! scripted port, and the two rules each tool must keep. The coordination endpoint's
//! board-notice tool shares the caller, the served API and the input helpers.
use std::{
    future::{Future, ready},
    pin::Pin,
    sync::Arc,
};

use central_tool_port::{CentralSubmission, CentralToolPayload, LinkRefusal, MessageFrontRefusal};
use collaboration_service::FakeCentralToolPort;
use collaboration_service::collaboration_application::link_tool_operations::LinkToolOperations;
use collaboration_service::collaboration_application::message_operations::{
    MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
};
use rmcp::model::ContentBlock;
use serde_json::{Value, json};
use switchboard_coordination_ports::message_tools::{SessionId, SessionRef};

use crate::api_test_harness::{ServedApi, api_config, test_identity};

pub(super) const MACHINE: &str = "019a0000-0000-7000-8000-000000000061";
pub(super) const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000062";
pub(in crate::mcp_server) const READER: &str = "reader";

struct OneKnownSession;

impl MessageSessionDirectory for OneKnownSession {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(if session_id.as_str() == READER {
            MessageSessionPresence::KnownOnce
        } else {
            MessageSessionPresence::UnknownSession
        }))
    }
}

pub(super) fn reply(result: &Value) -> Value {
    json!({"kind":"workspace","reply":{"result":result,"actors":[]}})
}

fn central_answer(result: &Value) -> CentralSubmission {
    CentralSubmission::Answered(serde_json::from_value(reply(result)).unwrap())
}

pub(super) fn answered(result: &Value) -> Result<CentralSubmission, LinkRefusal> {
    Ok(central_answer(result))
}

pub(in crate::mcp_server) fn text_of(result: &rmcp::model::CallToolResult) -> String {
    result
        .content
        .first()
        .and_then(ContentBlock::as_text)
        .map(|text| text.text.clone())
        .unwrap_or_default()
}

pub(in crate::mcp_server) fn admitted_reader() -> SessionRef {
    SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: READER.parse().unwrap(),
    }
}

/// Serves the collaboration API with the link family over `port`.
pub(in crate::mcp_server) async fn serve(
    port: Arc<FakeCentralToolPort>,
    directory: &std::path::Path,
) -> ServedApi {
    let link_tools = LinkToolOperations::new(
        Arc::new(V0MessageAdmission::new(
            MACHINE.parse().unwrap(),
            Arc::new(OneKnownSession),
        )),
        port,
        Arc::new(router_clock::ManualClock::new(
            "2026-11-28T12:00:00Z".parse().unwrap(),
        )),
    );
    ServedApi::tcp(&api_config(
        test_identity().build().with_link_tools(link_tools),
        directory,
    ))
    .await
}

/// `args` with `name` set to `value`.
pub(in crate::mcp_server) fn with(args: &Value, name: &str, value: Value) -> Value {
    let mut input = args.clone();
    input
        .as_object_mut()
        .unwrap()
        .insert(name.to_owned(), value);
    input
}

/// `args` without `name`.
pub(in crate::mcp_server) fn without(args: &Value, name: &str) -> Value {
    let mut input = args.clone();
    input.as_object_mut().unwrap().remove(name);
    input
}

/// The success-or-error rule: Central's done answer is an MCP success with its text; every
/// other answer is a tool error carrying the same typed output, whose text is the content.
pub(super) async fn assert_success_only_for_done(
    tool: &str,
    args: Value,
    done: &Value,
    done_text: &str,
    payload: CentralToolPayload,
) {
    assert_success_only_for_done_with_own_posts(tool, args, done, done_text, payload, None).await;
}

/// The same rule for a thread read that also lists the caller's own pending posts: every
/// answer after admission carries `own_posts`, the port's empty outbox here.
pub(super) async fn assert_success_only_for_done_with_own_posts(
    tool: &str,
    args: Value,
    done: &Value,
    done_text: &str,
    payload: CentralToolPayload,
    own_posts: Option<Value>,
) {
    // Arrange
    let refused = json!({"kind":"refused","answer":{"kind":"workspaceNotAllowed"}});
    let unavailable = json!({"kind":"centralUnavailable"});
    let failing = [
        (
            json!({"state":"answered","reply":reply(&refused)}),
            answered(&refused),
        ),
        (
            json!({"state":"answered","reply":reply(&unavailable)}),
            answered(&unavailable),
        ),
        (
            json!({"state":"readAnswerLost"}),
            Ok(CentralSubmission::ReadAnswerLost),
        ),
        (
            json!({"state":"refused","code":{"kind":"routerNotReady","state":"starting"}}),
            Err(LinkRefusal::RouterNotReady {
                state: MessageFrontRefusal::Starting,
            }),
        ),
    ];
    let port = Arc::new(FakeCentralToolPort::answering(
        std::iter::once(answered(done)).chain(failing.iter().map(|(_, outcome)| outcome.clone())),
    ));
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;

    // Act
    let success = served.call_tool(tool, args.clone()).await;
    let mut errors = Vec::new();
    for _ in &failing {
        errors.push(served.call_tool(tool, args.clone()).await);
    }

    // Assert
    assert_ne!(success.is_error, Some(true), "{tool}: {success:?}");
    let mut expected = json!({"result":{"state":"answered","reply":reply(done)},"text":done_text});
    if let Some(own_posts) = &own_posts {
        expected["ownPendingPosts"] = own_posts.clone();
    }
    assert_eq!(success.structured_content, Some(expected), "{tool}");
    assert_eq!(text_of(&success), done_text, "{tool}");
    for ((expected, _), error) in failing.iter().zip(errors) {
        assert_eq!(error.is_error, Some(true), "{tool}: {expected}");
        let structured = error.structured_content.clone().unwrap();
        assert_eq!(structured["result"], *expected, "{tool}");
        assert_eq!(
            structured.get("ownPendingPosts"),
            own_posts.as_ref(),
            "{tool}: {expected}"
        );
        let text = structured["text"].as_str().unwrap();
        assert!(text.len() > "Central answered.".len(), "{tool}: {text}");
        assert_eq!(
            text_of(&error),
            text,
            "{tool}: the content text is the typed text"
        );
    }
    assert_eq!(
        port.submitted(),
        vec![(admitted_reader(), payload); failing.len() + 1],
        "{tool}"
    );
    served.stop().await;
}

/// Each case is refused with its code before anything reaches Central.
pub(super) async fn assert_refused_before_central(tool: &str, cases: Vec<(Value, Value)>) {
    // Arrange
    let port = Arc::new(FakeCentralToolPort::default());
    let directory = tempfile::tempdir().unwrap();
    let served = serve(port.clone(), directory.path()).await;

    for (input, code) in cases {
        // Act
        let result = served.call_tool(tool, input).await;

        // Assert
        assert_eq!(result.is_error, Some(true), "{tool}: {code}");
        let structured = result.structured_content.clone().unwrap();
        assert_eq!(
            structured["result"],
            json!({"state":"refused","code":code}),
            "{tool}"
        );
        assert_eq!(text_of(&result), structured["text"].as_str().unwrap());
    }
    assert!(
        port.submitted().is_empty(),
        "{tool}: no refused input reaches Central"
    );
    served.stop().await;
}
