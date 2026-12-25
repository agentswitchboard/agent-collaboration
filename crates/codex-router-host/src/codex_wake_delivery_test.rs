//! The wake adapter, native route and dispatch run together against a recording app-server.
use super::*;
use crate::push_delivery_test_support::{MACHINE, SESSION, manual_clock, wake_request};
use codex_native_integration::{NativeOperation, NativePayloadSchemas, NativeSchemaBundle};
use collaboration_protocol::{CodexGeneration, DeliveryRejectionReason};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, EndpointDirectory, NativeControlBackend, NativeGenerationGate,
    UnmaterializedThreadHolder,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueSchema {
    Available,
    Absent,
    RemovedAfterPresence,
}

struct NativeRoute {
    route: CodexAppServerDeliveryRoute,
    directory: EndpointDirectory,
    gate: NativeGenerationGate,
    socket: PathBuf,
    endpoint: EndpointRef,
    schema: QueueSchema,
}

impl NativeRoute {
    fn publish(&self, number: u64, queue: bool) {
        let mut definitions = serde_json::Map::new();
        for name in [
            "ThreadRead",
            "ThreadResume",
            "ThreadStart",
            "ThreadTurnsList",
            "ThreadLoadedList",
            "TurnStart",
            "TurnSteer",
            "TurnInterrupt",
            "ThreadQueueAdd",
        ] {
            if name == "ThreadQueueAdd" && !queue {
                continue;
            }
            definitions.insert(format!("{name}Params"), json!({"type":"object"}));
            definitions.insert(format!("{name}Response"), json!({"type":"object"}));
        }
        let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&json!({"definitions":{"v2": definitions}})).unwrap(),
        )]))
        .unwrap();
        let schemas = Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap());
        assert_eq!(schemas.supports_operation(NativeOperation::QueueAdd), queue);
        let generation: CodexGeneration = serde_json::from_value(json!({
            "serviceEpoch": MACHINE, "generation": number
        }))
        .unwrap();
        self.directory.publish(serde_json::from_value(json!({
            "endpoint": self.endpoint, "label":"Fixture",
            "availability":{"state":"available","observedAt":"2026-12-07T10:00:00Z"},
            "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"native.sock",
                "schemaDigest":schemas.schema_digest(),"generation":generation}]
        })).unwrap()).unwrap();
        self.gate
            .activate(generation, self.socket.clone(), Some(schemas))
            .unwrap();
    }
}

impl CodexHostTextRoute for NativeRoute {
    fn presence<'a>(&'a self, target: &'a SessionRef) -> DeliveryFuture<'a, RoutePresence> {
        Box::pin(async move {
            let presence = CodexHostTextRoute::presence(&self.route, target).await?;
            if self.schema == QueueSchema::RemovedAfterPresence {
                assert_eq!(presence, RoutePresence::Running);
                self.gate.retire().unwrap();
                self.publish(2, false);
            }
            Ok(presence)
        })
    }

    fn write_host_text(&self, text: CodexHostText) -> DeliveryFuture<'_, NativeDeliveryResult> {
        Box::pin(async move {
            let unsupported =
                text.mode == NativeMessageDelivery::Queue && self.schema != QueueSchema::Available;
            let result = self.route.write_host_text(text).await?;
            if unsupported {
                assert!(
                    matches!(&result.receipt().outcome, DeliveryOutcome::Rejected(rejection)
                    if rejection.reason == DeliveryRejectionReason::QueueUnsupported)
                );
                assert_eq!(
                    result.unsent_cause(),
                    Some(UnsentCause::for_rejection(
                        DeliveryRejectionReason::QueueUnsupported
                    ))
                );
            }
            Ok(result)
        })
    }
}

#[derive(Default)]
struct NativeTraffic {
    connections: usize,
    writes: Vec<(String, Value)>,
}

impl NativeTraffic {
    async fn serve(&mut self, listener: &UnixListener, status: &str) {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            self.connections += 1;
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(frame))) = socket.next().await {
                let request: Value = serde_json::from_str(&frame).unwrap();
                let method = request["method"].as_str().unwrap();
                let result = match method {
                    "initialize" => json!({}),
                    "initialized" => continue,
                    "thread/read" => json!({"thread":{"id":SESSION,"status":{"type":status}}}),
                    "thread/turns/list" => {
                        json!({"data":[{"id":"active-turn","status":"inProgress"}],
                        "nextCursor":null,"backwardsCursor":null})
                    }
                    "turn/start" | "turn/steer" | "thread/queue/add" => {
                        self.writes
                            .push((method.to_owned(), request["params"].clone()));
                        json!({"turn":{"id":"new-turn"},"turnId":"active-turn","queuedSubmission":{"id":"queued"}})
                    }
                    other => panic!("unexpected native method {other}"),
                };
                socket
                    .send(Message::text(
                        json!({"id":request["id"],"result":result}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
        }
    }
}

async fn check_wake(
    schema: QueueSchema,
    status: &str,
    mode: MessageDelivery,
    expected: Result<&str, MessageRefusal>,
) {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("native.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let endpoint: EndpointRef = serde_json::from_value(json!({
        "serviceId": MACHINE, "endpointId": "codex-local"
    }))
    .unwrap();
    let directory = EndpointDirectory::new(endpoint.service_id.clone());
    let gate = NativeGenerationGate::default();
    let route = Arc::new(NativeRoute {
        route: CodexAppServerDeliveryRoute::new(
            endpoint.service_id.clone(),
            directory.clone(),
            NativeControlBackend {
                endpoint: endpoint.clone(),
                gate: gate.clone(),
                codex_home: root.path().to_owned(),
            },
            Arc::new(UnmaterializedThreadHolder::new()),
        ),
        directory,
        gate,
        socket,
        endpoint: endpoint.clone(),
        schema,
    });
    route.publish(1, schema != QueueSchema::Absent);
    let clock = manual_clock();
    let adapter = CodexAppServerWakeAdapter::new(
        route,
        endpoint,
        MACHINE.parse().unwrap(),
        "Build Mac".to_owned().try_into().unwrap(),
        clock.clone(),
    );
    let request = wake_request(mode, false);
    let mut traffic = NativeTraffic::default();
    let outcome = tokio::select! {
        biased;
        () = traffic.serve(&listener, status) => panic!("the server stopped"),
        result = adapter.offer_wake(&request) => result,
    };

    let handover = match expected {
        Ok(method) => {
            let [(observed, params)] = traffic.writes.as_slice() else {
                panic!("expected one {method} for {schema:?} {status} {mode:?}");
            };
            assert_eq!(observed, method);
            assert_eq!(params["threadId"], SESSION);
            if method == "turn/steer" {
                assert_eq!(params["expectedTurnId"], "active-turn");
            }
            assert_eq!(
                params["input"][0]["text"],
                format!(
                    "⏰ Router wake @Build Mac · \"check the build\" · router://{MACHINE}/push/{}",
                    request.message_id
                )
            );
            WakeHandoverOutcome::Accepted {
                accepted_at: clock.utc_now(),
            }
        }
        Err(reason) => {
            assert!(traffic.writes.is_empty());
            if reason == MessageRefusal::CannotQueue {
                assert_eq!(
                    traffic.connections, 1,
                    "only the presence probe may connect"
                );
            }
            WakeHandoverOutcome::Refused(reason)
        }
    };
    assert_eq!(
        outcome,
        WakeTierOutcome::Handled(Ok(handover)),
        "{schema:?} {status} {mode:?}"
    );
}

async fn check_modes(schema: QueueSchema, queue: Result<&str, MessageRefusal>) {
    use MessageDelivery::{Auto, Queue, Steer};
    for (status, mode, expected) in [
        ("idle", Auto, Ok("turn/start")),
        ("idle", Queue, queue),
        ("idle", Steer, Err(MessageRefusal::CannotSteer)),
        ("active", Auto, Ok("turn/steer")),
        ("active", Queue, queue),
        ("active", Steer, Ok("turn/steer")),
    ] {
        Box::pin(check_wake(schema, status, mode, expected)).await;
    }
}

#[tokio::test]
async fn codex_with_queue_preserves_all_three_modes() {
    check_modes(QueueSchema::Available, Ok("thread/queue/add")).await;
}

#[tokio::test]
async fn codex_without_queue_never_substitutes_a_steer() {
    check_modes(QueueSchema::Absent, Err(MessageRefusal::CannotQueue)).await;
}

#[tokio::test]
async fn losing_queue_support_after_presence_refuses_before_connecting_for_the_write() {
    for status in ["idle", "active"] {
        Box::pin(check_wake(
            QueueSchema::RemovedAfterPresence,
            status,
            MessageDelivery::Queue,
            Err(MessageRefusal::CannotQueue),
        ))
        .await;
    }
}
