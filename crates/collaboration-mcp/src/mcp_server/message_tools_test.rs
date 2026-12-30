use std::{
    future::{Future, ready},
    pin::Pin,
    sync::{Arc, Mutex},
};

use central_tool_port::MessageCallerRefusal;
use central_tool_port::MessageFrontRefusal;
use collaboration_service::collaboration_application::message_operations::{
    MessageOperations, MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
};
use serde_json::json;
use switchboard_coordination_ports::message_tools::{
    ADDRESS_FORMAT, AdmittedLocalSession, DirectMessageWrite, MachineId,
    MessageDeliveryObservation, MessageInboxRead, MessageOperationFuture, MessageUnitPort,
    Timestamp,
};

use super::*;
use crate::api_test_harness::{ServedApi, api_config, test_identity};

struct FixtureDirectory;

impl MessageSessionDirectory for FixtureDirectory {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(match session_id.as_str() {
            "sender" => MessageSessionPresence::KnownOnce,
            "closed" => MessageSessionPresence::SessionClosed,
            _ => MessageSessionPresence::UnknownSession,
        }))
    }
}

type FixtureWrite = (SessionRef, RequestId, SessionRef, PostText);

#[derive(Default)]
struct FixtureMessageUnit {
    last: Mutex<Option<FixtureWrite>>,
    front: Option<MessageFrontRefusal>,
}

impl MessageUnitPort for FixtureMessageUnit {
    fn check_available(&self) -> Result<(), MessageToolRefusal> {
        self.front
            .map_or(Ok(()), |front| Err(MessageToolRefusal::Front(front)))
    }

    fn read_inbox<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        read: MessageInboxRead,
    ) -> MessageOperationFuture<'call, MessageInboxPage> {
        match read {
            MessageInboxRead::Recent { limit: 20 } => {
                assert_eq!(caller.address().session_id.as_str(), "sender")
            }
            MessageInboxRead::Recent { limit: 1 } => {
                assert_eq!(caller.address().session_id.as_str(), "closed")
            }
            _ => panic!("unexpected inbox selection"),
        }
        Box::pin(ready(Ok(MessageInboxPage {
            resolved_senders: Default::default(),
            messages: Vec::new(),
        })))
    }

    fn submit<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        *self.last.lock().unwrap() = Some((
            caller.address().clone(),
            write.request_id.clone(),
            write.to,
            write.body,
        ));
        Box::pin(ready(Ok(MessageSendOutcome::InOutbox {
            request_id: write.request_id,
            flush_at: "2026-11-23T02:00:00Z".parse().unwrap(),
        })))
    }

    fn request_status<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: RequestId,
    ) -> MessageOperationFuture<'call, MessageWriteStatus> {
        let matched = self
            .last
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(owner, saved_id, _, _)| {
                owner == caller.address() && saved_id == &request_id
            });
        Box::pin(ready(Ok(if matched {
            MessageWriteStatus::Answered {
                delivery: MessageDeliveryObservation::Unknown,
                message_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
            }
        } else {
            MessageWriteStatus::NotFound
        })))
    }
}

const ENROLLED_MACHINE_ID: &str = "019a0000-0000-7000-8000-000000000001";
const V7_SERVICE_ID: &str = "019a0000-0000-7000-8000-0000000000aa";

pub(in crate::mcp_server) fn fixture_message_operations(
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> MessageOperations {
    message_operations(Arc::new(FixtureMessageUnit::default()), clock)
}

fn message_operations(
    unit: Arc<FixtureMessageUnit>,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> MessageOperations {
    MessageOperations::new(
        Arc::new(V0MessageAdmission::new(
            ENROLLED_MACHINE_ID.parse().unwrap(),
            Arc::new(FixtureDirectory),
        )),
        unit,
        clock,
    )
}

/// A Router whose local serviceId is a UUIDv7, as installs mint it, so a `to.machineId` can
/// carry it.
fn address_application(
    unit: Arc<FixtureMessageUnit>,
) -> collaboration_service::CollaborationApplication {
    let messages = message_operations(
        unit,
        Arc::new(router_clock::ManualClock::new(
            "2026-11-23T02:00:00Z".parse().unwrap(),
        )),
    );
    collaboration_service::ApplicationFixture::new(
        V7_SERVICE_ID,
        "019a0000-0000-7000-8000-0000000000ab",
    )
    .unwrap()
    .build()
    .with_messages(messages)
}

#[tokio::test]
async fn message_address_answers_the_callers_enrolled_pair_on_loopback_and_unix() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let unit = Arc::new(FixtureMessageUnit::default());
    let application = address_application(unit.clone());
    let tcp = ServedApi::tcp(&api_config(application.clone(), directory.path())).await;
    let unix = ServedApi::unix(
        &api_config(application, directory.path()),
        &directory.path().join("a.sock"),
    );
    let expected = SessionRef {
        machine_id: ENROLLED_MACHINE_ID.parse().unwrap(),
        session_id: "sender".parse().unwrap(),
    };

    for served in [tcp, unix] {
        // Act
        let answered = served
            .call_tool("message_address", json!({"callerSessionId":"sender"}))
            .await;
        let unknown = served
            .call_tool("message_address", json!({"callerSessionId":"unknown"}))
            .await;
        let to_service_id = served
            .call_tool(
                "message_send",
                json!({
                    "callerSessionId":"sender",
                    "to":{"machineId":V7_SERVICE_ID,"sessionId":"recipient"},
                    "body":"hello"
                }),
            )
            .await;

        // Assert
        assert_eq!(answered.is_error, Some(false));
        assert_eq!(
            serde_json::from_value::<MessageToolResult<MessageAddress>>(
                answered.structured_content.unwrap()
            )
            .unwrap(),
            MessageToolResult::Returned(MessageAddress {
                address: expected.clone()
            })
        );
        assert_eq!(
            answered.content[0].as_text().unwrap().text,
            format!(r#"{{"machineId":"{ENROLLED_MACHINE_ID}","sessionId":"sender"}}"#)
        );
        assert_eq!(
            serde_json::from_value::<MessageToolResult<MessageAddress>>(
                unknown.structured_content.unwrap()
            )
            .unwrap(),
            MessageToolResult::Refused(MessageToolRefusal::Caller(
                MessageCallerRefusal::UnknownSession
            ))
        );
        assert!(
            unknown.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("codex-router session admit")
        );
        assert_eq!(
            serde_json::from_value::<MessageToolResult<MessageSendOutcome>>(
                to_service_id.structured_content.unwrap()
            )
            .unwrap(),
            MessageToolResult::Refused(MessageToolRefusal::RouterServiceIdAddress)
        );
        assert!(unit.last.lock().unwrap().is_none());
        served.stop().await;
    }
}

#[tokio::test]
async fn message_address_names_the_enrollment_state_when_the_mac_is_not_enrolled() {
    // Arrange
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let unit = Arc::new(FixtureMessageUnit {
        front: Some(MessageFrontRefusal::NotEnrolled),
        ..FixtureMessageUnit::default()
    });
    let served = ServedApi::tcp(&api_config(address_application(unit), directory.path())).await;

    // Act
    let refused = served
        .call_tool("message_address", json!({"callerSessionId":"sender"}))
        .await;

    // Assert
    assert_eq!(refused.is_error, Some(true));
    assert_eq!(
        serde_json::from_value::<MessageToolResult<MessageAddress>>(
            refused.structured_content.unwrap()
        )
        .unwrap(),
        MessageToolResult::Refused(MessageToolRefusal::Front(MessageFrontRefusal::NotEnrolled))
    );
    assert_eq!(
        refused.content[0].as_text().unwrap().text,
        "This Mac is not enrolled."
    );
    served.stop().await;
}

#[tokio::test]
async fn a_closed_caller_reads_its_own_inbox_but_cannot_submit_a_message() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let unit = Arc::new(FixtureMessageUnit::default());
    let application = address_application(unit.clone());
    let tcp = ServedApi::tcp(&api_config(application.clone(), directory.path())).await;
    let unix = ServedApi::unix(
        &api_config(application, directory.path()),
        &directory.path().join("r.sock"),
    );
    for served in [tcp, unix] {
        let page = served
            .call_tool(
                "message_inbox",
                json!({"callerSessionId":"closed","limit":1}),
            )
            .await;
        let refused = served
            .call_tool(
                "message_send",
                json!({
                    "callerSessionId":"closed",
                    "to":{"machineId":ENROLLED_MACHINE_ID,"sessionId":"sender"},
                    "body":"should not leave"
                }),
            )
            .await;

        assert!(matches!(
            serde_json::from_value::<MessageToolResult<MessageInboxPage>>(page.structured_content.unwrap()).unwrap(),
            MessageToolResult::Returned(MessageInboxPage { messages, .. }) if messages.is_empty()
        ));
        assert_eq!(
            serde_json::from_value::<MessageToolResult<MessageSendOutcome>>(
                refused.structured_content.unwrap()
            )
            .unwrap(),
            MessageToolResult::Refused(MessageToolRefusal::Caller(
                MessageCallerRefusal::SessionClosed
            ))
        );
        assert!(unit.last.lock().unwrap().is_none());
        served.stop().await;
    }
}

#[tokio::test]
async fn message_routes_preserve_typed_results_on_loopback_and_unix() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let machine_id: MachineId = "019a0000-0000-7000-8000-000000000001".parse().unwrap();
    let mark = "2026-11-23T02:00:00Z";
    let unit = Arc::new(FixtureMessageUnit::default());
    let messages = MessageOperations::new(
        Arc::new(V0MessageAdmission::new(
            machine_id.clone(),
            Arc::new(FixtureDirectory),
        )),
        unit.clone(),
        Arc::new(router_clock::ManualClock::new(mark.parse().unwrap())),
    );
    let application = test_identity().build().with_messages(messages);
    let tcp = ServedApi::tcp(&api_config(application.clone(), directory.path())).await;
    let unix = ServedApi::unix(
        &api_config(application, directory.path()),
        &directory.path().join("c.sock"),
    );

    for served in [tcp, unix] {
        let invalid = served.call_tool("message_send", json!({
            "callerSessionId":"sender",
            "to":{"endpoint":{"serviceId":"legacy","endpointId":"legacy"},"sessionId":"recipient"},
            "body":"hello"
        })).await;
        let decoded = serde_json::from_value::<MessageToolResult<MessageSendOutcome>>(
            invalid.structured_content.unwrap(),
        )
        .unwrap();
        assert_eq!(
            decoded,
            MessageToolResult::Refused(MessageToolRefusal::InvalidAddress)
        );
        assert_eq!(invalid.content[0].as_text().unwrap().text, ADDRESS_FORMAT);
        assert!(ADDRESS_FORMAT.contains("whoami --json"));

        let refused = served
            .call_tool(
                "message_status",
                json!({
                    "callerSessionId":"unknown",
                    "requestId":"019a0000-0000-7000-8000-000000000002"
                }),
            )
            .await;
        let decoded = serde_json::from_value::<MessageToolResult<MessageWriteStatus>>(
            refused.structured_content.unwrap(),
        )
        .unwrap();
        assert_eq!(
            decoded,
            MessageToolResult::Refused(MessageToolRefusal::Caller(
                MessageCallerRefusal::UnknownSession
            ))
        );

        let sent = served.call_tool("message_send", json!({
            "callerSessionId":"sender",
            "to":{"machineId":"019a0000-0000-7000-8000-000000000003","sessionId":"recipient"},
            "body":"hello"
        })).await;
        let decoded = serde_json::from_value::<MessageToolResult<MessageSendOutcome>>(
            sent.structured_content.unwrap(),
        )
        .unwrap();
        let MessageToolResult::Returned(MessageSendOutcome::InOutbox {
            request_id,
            flush_at,
        }) = decoded
        else {
            panic!("expected the observed outbox receipt, got {decoded:?}");
        };
        assert_eq!(flush_at, mark.parse::<Timestamp>().unwrap());
        assert_eq!(
            sent.content[0].as_text().unwrap().text,
            format!("In outbox. Leaves at 2026-11-23T02:00:00+00:00.\nRequest id {request_id}.")
        );
        {
            let writes = unit.last.lock().unwrap();
            let (caller, saved_id, target, body) = writes.as_ref().unwrap();
            assert_eq!(caller.machine_id, machine_id);
            assert_eq!(caller.session_id.as_str(), "sender");
            assert_eq!(target.session_id.as_str(), "recipient");
            assert_eq!(body.as_str(), "hello");
            assert_eq!(saved_id, &request_id);
        }
        let status = served
            .call_tool(
                "message_status",
                json!({
                    "callerSessionId":"sender", "requestId":request_id
                }),
            )
            .await;
        let decoded = serde_json::from_value::<MessageToolResult<MessageWriteStatus>>(
            status.structured_content.unwrap(),
        )
        .unwrap();
        assert_eq!(
            decoded,
            MessageToolResult::Returned(MessageWriteStatus::Answered {
                message_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
                delivery: MessageDeliveryObservation::Unknown,
            })
        );
        let page = served
            .call_tool("message_inbox", json!({"callerSessionId":"sender"}))
            .await;
        let decoded: MessageToolResult<MessageInboxPage> =
            serde_json::from_value(page.structured_content.unwrap()).unwrap();
        let MessageToolResult::Returned(page) = decoded else {
            panic!("expected the admitted inbox page, got {decoded:?}");
        };
        assert!(page.messages.is_empty());
        // The removed acknowledge argument is refused, not ignored (messages/D11).
        let old_form = served
            .call_tool(
                "message_inbox",
                json!({"callerSessionId":"sender", "acknowledge":"W10"}),
            )
            .await;
        assert_eq!(
            serde_json::from_value::<MessageToolResult<MessageInboxPage>>(
                old_form.structured_content.unwrap()
            )
            .unwrap(),
            MessageToolResult::Refused(MessageToolRefusal::InvalidArguments)
        );
        served.stop().await;
    }
}
