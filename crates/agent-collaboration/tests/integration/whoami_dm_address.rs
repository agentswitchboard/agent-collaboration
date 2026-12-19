//! whoami reports the caller's direct-message address from the Router's message system
//! (messages/R29), and `message send` corrects a wrong `--to` before the outbox (messages/R30).
use std::{
    future::{Future, ready},
    os::unix::fs::PermissionsExt,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
};

use collaboration_client::central_tool_port::MessageFrontRefusal;
use collaboration_client::switchboard_coordination_ports::message_tools::{
    ADDRESS_FORMAT, AdmittedLocalSession, DirectMessageWrite, MessageInboxPage, MessageInboxRead,
    MessageOperationFuture, MessageSendOutcome, MessageToolRefusal, MessageToolResult,
    MessageUnitPort, MessageWriteStatus, RequestId, SessionId, SessionRef,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::message_operations::{
        MessageOperations, MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
    },
};
use serde_json::{Value, json};

/// A UUIDv7 serviceId, as installs mint it, so a `--to` can carry it as a machineId.
const SERVICE_ID: &str = "018f47d2-24d5-7a68-b9ec-6f759c39458f";
const ENROLLED_MACHINE_ID: &str = "019a0000-0000-7000-8000-000000000028";
const CALLER: &str = "dm-fixture-caller";
const MARK: &str = "2026-11-23T02:00:00Z";

/// Knows one caller session and records every write that reaches the outbox.
#[derive(Default)]
struct DmFixture {
    front: Option<MessageFrontRefusal>,
    submitted: Mutex<Vec<SessionRef>>,
}

impl MessageSessionDirectory for DmFixture {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(if session_id.as_str() == CALLER {
            MessageSessionPresence::KnownOnce
        } else {
            MessageSessionPresence::UnknownSession
        }))
    }
}

impl MessageUnitPort for DmFixture {
    fn check_available(&self) -> Result<(), MessageToolRefusal> {
        self.front
            .map_or(Ok(()), |front| Err(MessageToolRefusal::Front(front)))
    }

    fn read_inbox<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: MessageInboxRead,
    ) -> MessageOperationFuture<'call, MessageInboxPage> {
        Box::pin(ready(Err(MessageToolRefusal::InboxUnavailable)))
    }

    #[expect(
        clippy::unwrap_used,
        reason = "the fixture lock and static mark are valid"
    )]
    fn submit<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        self.submitted.lock().unwrap().push(write.to);
        Box::pin(ready(Ok(MessageSendOutcome::InOutbox {
            request_id: write.request_id,
            flush_at: MARK.parse().unwrap(),
        })))
    }

    fn request_status<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: RequestId,
    ) -> MessageOperationFuture<'call, MessageWriteStatus> {
        Box::pin(ready(Ok(MessageWriteStatus::NotFound)))
    }
}

/// Serves the real collaboration API with the real message application over `fixture`.
#[expect(clippy::unwrap_used, reason = "the served fixture must start")]
fn serve(directory: &Path, fixture: Arc<DmFixture>) -> ServedCollaborationApi {
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let peer = collaboration_runtime::load_installation_peer(directory).unwrap();
    let messages = MessageOperations::new(
        Arc::new(V0MessageAdmission::new(
            ENROLLED_MACHINE_ID.parse().unwrap(),
            fixture.clone(),
        )),
        fixture,
        Arc::new(router_clock::ManualClock::new(MARK.parse().unwrap())),
    );
    let application = ApplicationFixture::new(SERVICE_ID, SERVICE_ID)
        .unwrap()
        .with_installation_peer(peer)
        .unwrap()
        .build()
        .with_messages(messages);
    ServedCollaborationApi::start(directory, application).unwrap()
}

#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
async fn agent_collaboration(
    directory: &Path,
    caller: &str,
    arguments: &[&str],
) -> std::process::Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .arg("--service-directory")
        .arg(directory)
        .env("CODEX_THREAD_ID", caller)
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .output()
        .await
        .unwrap()
}

#[expect(clippy::unwrap_used, reason = "whoami prints one JSON envelope")]
fn whoami_record(output: &std::process::Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    envelope.pointer("/result/record").cloned().unwrap()
}

#[tokio::test]
async fn whoami_prints_the_enrolled_address_that_a_send_then_accepts() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let fixture = Arc::new(DmFixture::default());
    let api = serve(directory.path(), fixture.clone());

    // Act
    let json = agent_collaboration(directory.path(), CALLER, &["whoami", "--json"]).await;
    let text = agent_collaboration(directory.path(), CALLER, &["whoami"]).await;
    let record = whoami_record(&json);
    let pasted = serde_json::to_string(&record["dmAddress"]).unwrap();
    let send = agent_collaboration(
        directory.path(),
        CALLER,
        &[
            "message", "send", "--to", &pasted, "--body", "hello", "--json",
        ],
    )
    .await;

    // Assert
    let expected = json!({"machineId": ENROLLED_MACHINE_ID, "sessionId": CALLER});
    assert_eq!(record["machineId"], ENROLLED_MACHINE_ID);
    assert_eq!(record["serviceId"], SERVICE_ID);
    assert_eq!(record["dmAddress"], expected);
    assert!(record.get("dmAddressUnavailable").is_none(), "{record}");
    assert_eq!(record["sessionId"], CALLER);
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    let lines = text.lines().take(4).collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            format!(
                "machine: {ENROLLED_MACHINE_ID} · {}",
                record["machineLabel"].as_str().unwrap()
            ),
            format!("service: {SERVICE_ID}"),
            format!("peer: {}", record["peerId"].as_str().unwrap()),
            format!(
                r#"dm address: {{"machineId":"{ENROLLED_MACHINE_ID}","sessionId":"{CALLER}"}}"#
            ),
        ]
    );
    // The fixture Router lists no harness endpoints; the dm address is still deliverable.
    assert_eq!(record["endpointRegistered"], false);
    assert!(
        !text.contains("others cannot deliver to this session"),
        "{text}"
    );
    assert!(
        text.trim_end().ends_with(
            "note: endpoint codex-local is not registered with this Router; conversation prompts addressed to this endpoint cannot reach this session, but direct messages to the dm address can"
        ),
        "{text}"
    );
    assert!(send.status.success(), "{send:?}");
    assert!(matches!(
        serde_json::from_slice::<MessageToolResult<MessageSendOutcome>>(&send.stdout).unwrap(),
        MessageToolResult::Returned(MessageSendOutcome::InOutbox { .. })
    ));
    assert_eq!(
        serde_json::to_value(&*fixture.submitted.lock().unwrap()).unwrap(),
        json!([expected])
    );
    api.stop().await.unwrap();
}

#[tokio::test]
async fn a_send_to_the_service_id_or_a_non_address_is_refused_before_the_outbox() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let fixture = Arc::new(DmFixture::default());
    let api = serve(directory.path(), fixture.clone());
    let service_id_to = format!(r#"{{"machineId":"{SERVICE_ID}","sessionId":"other"}}"#);
    let endpoint_to = format!(
        r#"{{"endpoint":{{"serviceId":"{SERVICE_ID}","endpointId":"codex-local"}},"sessionId":"other"}}"#
    );

    // Act
    let service_id_json = agent_collaboration(
        directory.path(),
        CALLER,
        &[
            "message",
            "send",
            "--to",
            &service_id_to,
            "--body",
            "hello",
            "--json",
        ],
    )
    .await;
    let service_id_text = agent_collaboration(
        directory.path(),
        CALLER,
        &["message", "send", "--to", &service_id_to, "--body", "hello"],
    )
    .await;
    let mut shape_refusals = Vec::new();
    for to in [endpoint_to.as_str(), "codex-local/other"] {
        shape_refusals.push(
            agent_collaboration(
                directory.path(),
                CALLER,
                &["message", "send", "--to", to, "--body", "hello"],
            )
            .await,
        );
    }

    // Assert
    assert_eq!(
        service_id_json.status.code(),
        Some(3),
        "{service_id_json:?}"
    );
    assert_eq!(
        serde_json::from_slice::<MessageToolResult<MessageSendOutcome>>(&service_id_json.stdout)
            .unwrap(),
        MessageToolResult::Refused(MessageToolRefusal::RouterServiceIdAddress)
    );
    assert_eq!(
        String::from_utf8(service_id_text.stdout)
            .unwrap()
            .trim_end(),
        MessageToolRefusal::RouterServiceIdAddress.to_string()
    );
    for refused in shape_refusals {
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        assert_eq!(
            String::from_utf8(refused.stdout).unwrap().trim_end(),
            ADDRESS_FORMAT
        );
    }
    assert!(fixture.submitted.lock().unwrap().is_empty());
    api.stop().await.unwrap();
}

#[tokio::test]
async fn whoami_names_the_enrollment_state_and_still_succeeds_when_the_mac_is_not_enrolled() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let fixture = Arc::new(DmFixture {
        front: Some(MessageFrontRefusal::NotEnrolled),
        ..DmFixture::default()
    });
    let api = serve(directory.path(), fixture);

    // Act
    let json = agent_collaboration(directory.path(), CALLER, &["whoami", "--json"]).await;
    let text = agent_collaboration(directory.path(), CALLER, &["whoami"]).await;

    // Assert
    let record = whoami_record(&json);
    assert!(record["machineId"].is_null(), "{record}");
    assert!(record["dmAddress"].is_null(), "{record}");
    assert_eq!(record["serviceId"], SERVICE_ID);
    assert_eq!(
        record["dmAddressUnavailable"],
        json!({
            "kind": "refused",
            "refusal": {"kind": "front", "reason": "notEnrolled"},
            "message": "This Mac is not enrolled."
        })
    );
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.starts_with("machine: unavailable · "), "{text}");
    assert!(
        text.contains(&format!("\nservice: {SERVICE_ID}\n")),
        "{text}"
    );
    assert!(
        text.contains("\ndm address: unavailable: This Mac is not enrolled.\n"),
        "{text}"
    );
    // An unavailable dm address says nothing about direct messages; only the endpoint
    // limitation is stated.
    assert!(
        text.trim_end().ends_with(
            "note: endpoint codex-local is not registered with this Router; conversation prompts addressed to this endpoint cannot reach this session"
        ),
        "{text}"
    );
    assert!(
        !text.contains("others cannot deliver to this session"),
        "{text}"
    );
    api.stop().await.unwrap();
}

#[tokio::test]
async fn whoami_for_an_unknown_session_points_at_session_admit() {
    // Arrange
    let directory = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .tempdir()
        .unwrap();
    let api = serve(directory.path(), Arc::new(DmFixture::default()));

    // Act
    let json = agent_collaboration(directory.path(), "never-admitted", &["whoami", "--json"]).await;

    // Assert
    let record = whoami_record(&json);
    assert!(record["dmAddress"].is_null(), "{record}");
    assert!(record["machineId"].is_null(), "{record}");
    assert_eq!(
        record["dmAddressUnavailable"]["refusal"],
        json!({"kind": "caller", "reason": "unknownSession"})
    );
    assert!(
        record["dmAddressUnavailable"]["message"]
            .as_str()
            .unwrap()
            .contains("codex-router session admit"),
        "{record}"
    );
    api.stop().await.unwrap();
}

#[tokio::test]
async fn whoami_against_a_router_without_the_address_tool_reports_it_outdated() {
    use agent_session_inventory::test_support::fake_api_support::{
        FakeCollaborationApi, FakeReply,
    };
    // Arrange
    let mut router = FakeCollaborationApi::new(SERVICE_ID, SERVICE_ID).unwrap();
    let peer = "019a0000-0000-7000-8000-0000000000cc";
    let calls = router.serve(vec![
        FakeReply::Result(json!({"serviceEpoch":SERVICE_ID,"sequence":0,"endpoints":[]})),
        FakeReply::Result(json!({"serviceId":SERVICE_ID,"machineLabel":"older-mac","peerId":peer})),
        FakeReply::Error(json!({"code":-32602,"message":"tool not found","data":null})),
    ]);

    // Act
    let output = agent_collaboration(router.directory(), CALLER, &["whoami", "--json"]).await;

    // Assert
    let record = whoami_record(&output);
    assert_eq!(record["serviceId"], SERVICE_ID);
    assert_eq!(record["peerId"], peer);
    assert!(record["machineId"].is_null(), "{record}");
    assert!(record["dmAddress"].is_null(), "{record}");
    assert_eq!(record["dmAddressUnavailable"]["kind"], "routerOutdated");
    assert!(
        record["dmAddressUnavailable"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool message_address"),
        "{record}"
    );
    // The stand-in ends once it has answered its three replies. The CLI has exited, and the
    // routerOutdated reason above shows it received the third answer, so this join cannot
    // wait on a call that never came; no wall-clock bound is needed.
    let calls = calls.await.unwrap().unwrap();
    assert_eq!(
        calls,
        vec![
            json!({"tool":"endpoints_list","arguments":{}}),
            json!({"tool":"installation_show","arguments":{}}),
            json!({"tool":"message_address","arguments":{"callerSessionId":CALLER}}),
        ]
    );
}
