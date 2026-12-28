use crate::conversation_operation_recorder;
use codex_acp_adapter::{
    AcpSchemaCatalog, AcpSessionBinding, CodexPromptTurnEnded, CodexPromptTurnObserver,
    CodexPromptTurnOutcome, PendingAcpPrompt, PromptCommand, PromptEvent, PromptTaskInputs,
    SessionSetupInputs, bounded_acp_output, run_prompt_task_with_observer,
};
use codex_native_integration::{
    NativePayloadSchemas, NativeProtocolConnection, NativeSchemaBundle,
};
use conversation_operation_recorder::AcceptingConversationRecorder;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use session_event_model::{StopReason, TurnLostReason, TurnOutcome};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn prompt_rechecks_native_activity_before_starting_a_turn() {
    let mut catalog = AcpSchemaCatalog::load().unwrap();
    let schemas = permissive_native_schemas().unwrap();
    let generation = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )
    .unwrap();
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let connection = NativeProtocolConnection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    let backend = tokio::spawn(async move {
        let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        for (method, status) in [("thread/resume", "idle"), ("thread/read", "active")] {
            let frame = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            socket.send(Message::Text(json!({"id":request["id"],"result":{"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":status},"turns":[]}}}).to_string().into())).await.unwrap();
        }
        if let Some(Ok(frame)) = socket.next().await {
            assert!(
                frame.is_close(),
                "busy prompt sent another native request: {frame}"
            );
        }
    });
    let (session, _) = AcpSessionBinding::load_existing(
        &mut catalog,
        SessionSetupInputs {
            actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: std::sync::Arc::new(
                crate::recording_scratch_scopes::RecordingScratchScopes::default(),
            ),
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            connection,
            schemas,
            generation,
            params: json!({"sessionId":"thread-a","cwd":"/work","mcpServers":[]}),
        },
    )
    .await
    .unwrap();
    let error = PendingAcpPrompt::start(
        session,
        &mut catalog,
        json!("prompt"),
        &json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
    )
    .await
    .err()
    .expect("active native thread must reject prompt");
    assert_eq!(error.to_string(), "native session has an active turn");
    backend.await.unwrap();
}

#[tokio::test]
async fn failed_native_turn_keeps_its_error_instead_of_projecting_a_result() {
    let mut catalog = AcpSchemaCatalog::load().unwrap();
    let schemas = permissive_native_schemas().unwrap();
    let generation = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )
    .unwrap();
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let connection = NativeProtocolConnection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    let backend = tokio::spawn(async move {
        let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        for (method, result) in [
            (
                "thread/resume",
                json!({"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}),
            ),
            (
                "thread/read",
                json!({"thread":{"id":"thread-a","status":{"type":"idle"},"turns":[]}}),
            ),
            ("turn/start", json!({"turn":{"id":"turn-a"}})),
        ] {
            let frame = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            socket
                .send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
        }
        socket.send(Message::Text(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread-a","turnId":"turn-a","itemId":"partial-message","delta":"partial answer"}}).to_string().into())).await.unwrap();
        socket.send(Message::Text(json!({"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":"failed"}}}).to_string().into())).await.unwrap();
        if let Some(Ok(frame)) = socket.next().await {
            assert!(
                frame.is_close(),
                "failed terminal caused another native request: {frame}"
            );
        }
    });
    let (session, _) = AcpSessionBinding::load_existing(
        &mut catalog,
        SessionSetupInputs {
            actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: std::sync::Arc::new(
                crate::recording_scratch_scopes::RecordingScratchScopes::default(),
            ),
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            connection,
            schemas,
            generation,
            params: json!({"sessionId":"thread-a","cwd":"/work","mcpServers":[]}),
        },
    )
    .await
    .unwrap();
    let mut prompt = PendingAcpPrompt::start(
        session,
        &mut catalog,
        json!("prompt"),
        &json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
    )
    .await
    .unwrap();
    assert!(matches!(
        prompt.next_event(&mut catalog).await.unwrap(),
        Some(PromptEvent::Update(update))
            if update["params"]["update"]["content"]["text"] == "partial answer"
    ));
    let Some(PromptEvent::Terminal(terminal)) = prompt.next_event(&mut catalog).await.unwrap()
    else {
        panic!("failed terminal was not delivered");
    };
    assert_eq!(
        terminal["error"]["message"],
        "Native prompt did not complete successfully"
    );
    assert!(terminal.get("result").is_none());
    drop(prompt);
    backend.await.unwrap();
}

#[derive(Default)]
struct RecordingCodexTurnObserver {
    started: Mutex<Vec<(String, String)>>,
    ended: Mutex<Vec<CodexPromptTurnEnded>>,
    on_started: Notify,
}

impl CodexPromptTurnObserver for RecordingCodexTurnObserver {
    fn observe_turn_started(&self, session_id: String, turn_id: String) {
        self.started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((session_id, turn_id));
        self.on_started.notify_one();
    }

    fn observe_turn_ended(&self, ended: CodexPromptTurnEnded) {
        self.ended
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ended);
    }
}

fn permissive_native_schemas() -> Result<Arc<NativePayloadSchemas>, Box<dyn std::error::Error>> {
    let definitions: serde_json::Map<String, Value> = [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ]
    .into_iter()
    .flat_map(|name| {
        [
            (format!("{name}Params"), json!({"type":"object"})),
            (format!("{name}Response"), json!({"type":"object"})),
        ]
    })
    .collect();
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(
            &json!({"definitions":{"v2":definitions,"ServerRequest":{"type":"object"},"ServerNotification":{"type":"object"}}}),
        )?,
    )]))?;
    Ok(Arc::new(NativePayloadSchemas::from_bundle(&bundle)?))
}

#[tokio::test]
async fn prompt_turn_observer_fires_once_with_session_turn_and_stop_reason() {
    for (status, expected_outcome) in [
        (
            "completed",
            TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        ),
        (
            "failed",
            TurnOutcome::Lost {
                reason: TurnLostReason::ProviderTurnFailed,
            },
        ),
    ] {
        let mut catalog = AcpSchemaCatalog::load().unwrap();
        let schemas = permissive_native_schemas().unwrap();
        let generation = serde_json::from_value(
            json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
        )
        .unwrap();
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let backend = tokio::spawn(async move {
            let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            for (method, result) in [
                (
                    "thread/resume",
                    json!({"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":"thread-a","status":{"type":"idle"},"turns":[]}}),
                ),
                ("turn/start", json!({"turn":{"id":"turn-a"}})),
            ] {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], method);
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            socket
                .send(Message::Text(
                    json!({"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-a","status":status}}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            if status == "completed" {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], "thread/read");
                socket
                    .send(Message::Text(
                        json!({
                            "id": request["id"],
                            "result": {
                                "thread": {
                                    "id": "thread-a",
                                    "status": {"type": "idle"},
                                    "model": "gpt-5",
                                    "reasoningEffort": "medium",
                                    "createdAt": 1,
                                    "turns": []
                                }
                            }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await
                    .unwrap();
            }
            if let Some(Ok(frame)) = socket.next().await {
                assert!(
                    frame.is_close(),
                    "unexpected trailing native frame: {frame}"
                );
            }
        });
        let (session, _) = AcpSessionBinding::load_existing(
            &mut catalog,
            SessionSetupInputs {
                actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
                scratch_scopes: std::sync::Arc::new(
                    crate::recording_scratch_scopes::RecordingScratchScopes::default(),
                ),
                operation_id: None,
                recorder: Arc::new(AcceptingConversationRecorder),
                connection,
                schemas,
                generation,
                params: json!({"sessionId":"thread-a","cwd":"/work","mcpServers":[]}),
            },
        )
        .await
        .unwrap();
        let observer = Arc::new(RecordingCodexTurnObserver::default());
        let mut prompt = PendingAcpPrompt::start(
            session,
            &mut catalog,
            json!("prompt"),
            &json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
        )
        .await
        .unwrap()
        .with_turn_observer(Some(
            Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>
        ));
        assert_eq!(
            observer.started.lock().unwrap().as_slice(),
            &[("thread-a".to_owned(), "turn-a".to_owned())],
            "observer must record turn start once for status={status}"
        );
        let Some(PromptEvent::Terminal(_)) = prompt.next_event(&mut catalog).await.unwrap() else {
            panic!("terminal event was not delivered for status={status}");
        };
        assert_eq!(
            observer.ended.lock().unwrap().as_slice(),
            &[CodexPromptTurnEnded {
                session_id: "thread-a".to_owned(),
                turn_id: "turn-a".to_owned(),
                outcome: CodexPromptTurnOutcome::Turn(expected_outcome),
            }],
            "observer must fire exactly once for status={status}"
        );
        drop(prompt);
        backend.await.unwrap();
    }
}

async fn load_binding_for_task(
    connection: NativeProtocolConnection,
    schemas: Arc<NativePayloadSchemas>,
) -> Result<AcpSessionBinding, Box<dyn std::error::Error>> {
    let mut catalog = AcpSchemaCatalog::load()?;
    let generation = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )?;
    let (session, _) = AcpSessionBinding::load_existing(
        &mut catalog,
        SessionSetupInputs {
            actor_policy: codex_acp_adapter::CreateActorPolicy::LocalSessions,
            scratch_scopes: std::sync::Arc::new(
                crate::recording_scratch_scopes::RecordingScratchScopes::default(),
            ),
            operation_id: None,
            recorder: Arc::new(AcceptingConversationRecorder),
            connection,
            schemas,
            generation,
            params: json!({"sessionId":"thread-a","cwd":"/work","mcpServers":[]}),
        },
    )
    .await?;
    Ok(session)
}

#[tokio::test]
async fn prompt_task_observer_reports_retired_cancel_confirmed_and_cancel_not_dispatched() {
    // 1. Retired mid-turn -> drop guard reports ProviderRetired once.
    {
        let schemas = permissive_native_schemas().unwrap();
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let backend = tokio::spawn(async move {
            let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            for (method, result) in [
                (
                    "thread/resume",
                    json!({"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":"thread-a","status":{"type":"idle"},"turns":[]}}),
                ),
                ("turn/start", json!({"turn":{"id":"turn-retired"}})),
            ] {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], method);
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            let _ = socket.next().await;
        });
        let session = load_binding_for_task(connection, schemas).await.unwrap();
        let observer = Arc::new(RecordingCodexTurnObserver::default());
        let (_cmd_tx, cmd_rx) = mpsc::channel(4);
        let (output, _out_rx) = bounded_acp_output(CancellationToken::new());
        let retired = CancellationToken::new();
        let task = tokio::spawn(run_prompt_task_with_observer(
            PromptTaskInputs {
                session,
                request_id: json!("prompt-retired"),
                params: json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
                commands: cmd_rx,
                output,
                retired: retired.clone(),
            },
            Some(Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>),
        ));
        observer.on_started.notified().await;
        retired.cancel();
        let _completion = task.await.unwrap();
        assert_eq!(
            observer.ended.lock().unwrap().as_slice(),
            &[CodexPromptTurnEnded {
                session_id: "thread-a".to_owned(),
                turn_id: "turn-retired".to_owned(),
                outcome: CodexPromptTurnOutcome::Turn(TurnOutcome::Lost {
                    reason: TurnLostReason::ProviderRetired,
                }),
            }],
            "retired prompt task must report ProviderRetired exactly once"
        );
        backend.await.unwrap();
    }

    // 2. Cancel confirmed -> observer reports StopReason::Cancelled once.
    {
        let schemas = permissive_native_schemas().unwrap();
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let backend = tokio::spawn(async move {
            let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            for (method, result) in [
                (
                    "thread/resume",
                    json!({"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":"thread-a","status":{"type":"idle"},"turns":[]}}),
                ),
                ("turn/start", json!({"turn":{"id":"turn-cancelled"}})),
                ("turn/interrupt", json!({})),
            ] {
                let frame = socket.next().await.unwrap().unwrap();
                let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(request["method"], method);
                socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            let _ = socket.next().await;
        });
        let session = load_binding_for_task(connection, schemas).await.unwrap();
        let observer = Arc::new(RecordingCodexTurnObserver::default());
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (output, _out_rx) = bounded_acp_output(CancellationToken::new());
        let task = tokio::spawn(run_prompt_task_with_observer(
            PromptTaskInputs {
                session,
                request_id: json!("prompt-cancel"),
                params: json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
                commands: cmd_rx,
                output,
                retired: CancellationToken::new(),
            },
            Some(Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>),
        ));
        observer.on_started.notified().await;
        cmd_tx.send(PromptCommand::Cancel).await.unwrap();
        let completion = task.await.unwrap();
        assert_eq!(
            completion.terminal.as_ref().unwrap()["result"]["_meta"]["codex-router/nativeInterruption"]
                ["state"],
            "confirmed"
        );
        assert_eq!(
            observer.ended.lock().unwrap().as_slice(),
            &[CodexPromptTurnEnded {
                session_id: "thread-a".to_owned(),
                turn_id: "turn-cancelled".to_owned(),
                outcome: CodexPromptTurnOutcome::Turn(TurnOutcome::Ended {
                    stop_reason: StopReason::Cancelled,
                    local_cause: None,
                }),
            }],
            "confirmed cancel must report Cancelled exactly once"
        );
        drop(completion);
        backend.await.unwrap();
    }

    // 3. Cancel before dispatch ("notDispatched") -> neither start nor end is reported.
    {
        let schemas = permissive_native_schemas().unwrap();
        let (client, server) = tokio::net::UnixStream::pair().unwrap();
        let connection = NativeProtocolConnection::from_websocket(
            WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        );
        let backend = tokio::spawn(async move {
            let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let frame = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], "thread/resume");
            socket
                .send(Message::Text(
                    json!({"id":request["id"],"result":{"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await;
        });
        let session = load_binding_for_task(connection, schemas).await.unwrap();
        let observer = Arc::new(RecordingCodexTurnObserver::default());
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let (output, _out_rx) = bounded_acp_output(CancellationToken::new());
        cmd_tx.send(PromptCommand::Cancel).await.unwrap();
        let completion = run_prompt_task_with_observer(
            PromptTaskInputs {
                session,
                request_id: json!("prompt-not-dispatched"),
                params: json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
                commands: cmd_rx,
                output,
                retired: CancellationToken::new(),
            },
            Some(Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>),
        )
        .await;
        assert_eq!(
            completion.terminal.as_ref().unwrap()["result"]["_meta"]["codex-router/nativeInterruption"]
                ["state"],
            "notDispatched"
        );
        assert!(observer.started.lock().unwrap().is_empty());
        assert!(observer.ended.lock().unwrap().is_empty());
        drop(completion);
        backend.await.unwrap();
    }
}

#[tokio::test]
async fn prompt_task_observer_reports_normal_end_after_unbound_approval() {
    let schemas = permissive_native_schemas().unwrap();
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let connection = NativeProtocolConnection::from_websocket(
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
    );
    let backend = tokio::spawn(async move {
        let mut socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        for (method, result) in [
            (
                "thread/resume",
                json!({"cwd":"/work","thread":{"id":"thread-a","cwd":"/work","status":{"type":"idle"},"turns":[]}}),
            ),
            (
                "thread/read",
                json!({"thread":{"id":"thread-a","status":{"type":"idle"},"turns":[]}}),
            ),
            ("turn/start", json!({"turn":{"id":"turn-approval"}})),
        ] {
            let frame = socket.next().await.unwrap().unwrap();
            let request: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            socket
                .send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
        }
        socket
            .send(Message::Text(
                json!({
                    "id": 99,
                    "method": "item/commandExecution/requestApproval",
                    "params": {"threadId": "thread-a", "turnId": "turn-approval","itemId":"cmd","command":"echo ok"}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let reply = socket.next().await.unwrap().unwrap();
        let reply_json: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(
            reply_json,
            json!({"id":99,"error":{"code":-32000,"message":"Approval turn is not bound"}})
        );
        socket.send(Message::text(json!({"method":"turn/completed","params":{"threadId":"thread-a","turn":{"id":"turn-approval","status":"completed"}}}).to_string())).await.unwrap();
        let frame = socket.next().await.unwrap().unwrap();
        let read: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(read["method"], "thread/read");
        socket.send(Message::text(json!({"id":read["id"],"result":{"thread":{"id":"thread-a","model":"fixture","reasoningEffort":"medium","createdAt":1,"updatedAt":1}}}).to_string())).await.unwrap();
        let _ = socket.next().await;
    });
    let session = load_binding_for_task(connection, schemas).await.unwrap();
    let observer = Arc::new(RecordingCodexTurnObserver::default());
    let (_cmd_tx, cmd_rx) = mpsc::channel(4);
    let (output, _out_rx) = bounded_acp_output(CancellationToken::new());
    let completion = run_prompt_task_with_observer(
        PromptTaskInputs {
            session,
            request_id: json!("prompt-approval"),
            params: json!({"sessionId":"thread-a","prompt":[{"type":"text","text":"work"}]}),
            commands: cmd_rx,
            output,
            retired: CancellationToken::new(),
        },
        Some(Arc::clone(&observer) as Arc<dyn CodexPromptTurnObserver>),
    )
    .await;
    assert_eq!(
        observer.ended.lock().unwrap().as_slice(),
        &[CodexPromptTurnEnded {
            session_id: "thread-a".to_owned(),
            turn_id: "turn-approval".to_owned(),
            outcome: CodexPromptTurnOutcome::Turn(TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None
            }),
        }]
    );
    drop(completion);
    backend.await.unwrap();
}
