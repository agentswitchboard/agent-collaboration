//! An ACP error answers the client but does not prove that the native turn stopped.
use super::{AcceptingConversationRecorder, EmptyCatalog, TestBindingHolder, fixture_schemas};
use codex_acp_adapter::{AcpConnectionInputs, serve_acp_connection};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use std::{io, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{UnixListener, UnixStream},
};
use tokio_tungstenite::tungstenite::{Error as SocketError, Message, error::ProtocolError};

const THREAD: &str = "attached-thread";
const TURN: &str = "first-turn";

fn invalid_update() -> Value {
    json!({"method":"item/agentMessage/delta","params":{
        "threadId":THREAD,"turnId":TURN,"itemId":"message","delta":false
    }})
}

struct NativeTrace {
    interrupt: Value,
    starts: usize,
}

async fn native_peer(
    listener: UnixListener,
    fault: Value,
    confirm_interrupt: bool,
) -> io::Result<NativeTrace> {
    let mut trace = NativeTrace {
        interrupt: Value::Null,
        starts: 0,
    };
    for first in [true, false] {
        let (stream, _) = listener.accept().await?;
        let mut wire = tokio_tungstenite::accept_async(stream)
            .await
            .map_err(io::Error::other)?;
        while let Some(frame) = wire.next().await {
            let frame = match frame {
                Ok(Message::Close(_))
                | Err(SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake)) => break,
                other => other.map_err(io::Error::other)?,
            };
            let request: Value = serde_json::from_str(frame.to_text().map_err(io::Error::other)?)?;
            if first && request.get("id").and_then(Value::as_u64) == Some(901) {
                assert_eq!(
                    request,
                    json!({"id":901,"error":{"code":-32000,"message":"Unsupported Codex request"}})
                );
                wire.send(Message::text(invalid_update().to_string()))
                    .await
                    .map_err(io::Error::other)?;
                continue;
            }
            let method = request
                .get("method")
                .and_then(Value::as_str)
                .ok_or_else(|| io::Error::other("missing native method"))?;
            if method == "initialized" {
                continue;
            }
            let id = request
                .get("id")
                .ok_or_else(|| io::Error::other("missing native id"))?;
            let result = match method {
                "initialize" => json!({}),
                // Idle passes the activity check. Without turn history it cannot
                // independently resolve a rejected interrupt on reload.
                "thread/resume" => json!({"cwd":"/work","model":"fixture","thread":{
                    "id":THREAD,"cwd":"/work","status":{"type":"idle"}
                }}),
                "thread/read" => json!({"thread":{"id":THREAD,"status":{"type":"idle"},
                    "model":"fixture","reasoningEffort":"medium","createdAt":1,"updatedAt":1}}),
                "turn/start" => {
                    trace.starts += 1;
                    json!({"turn":{"id":if first { TURN } else { "next-turn" },"status":"inProgress"}})
                }
                "turn/interrupt" if first => {
                    trace.interrupt = request
                        .get("params")
                        .cloned()
                        .ok_or_else(|| io::Error::other("missing interrupt target"))?;
                    if confirm_interrupt {
                        json!({})
                    } else {
                        let rejection =
                            json!({"id":id,"error":{"code":-32603,"message":"interrupt refused"}});
                        wire.send(Message::Text(rejection.to_string().into()))
                            .await
                            .map_err(io::Error::other)?;
                        break;
                    }
                }
                _ => {
                    return Err(io::Error::other(format!(
                        "unexpected native method {method}"
                    )));
                }
            };
            let reply = json!({"id":id,"result":result});
            wire.send(Message::Text(reply.to_string().into()))
                .await
                .map_err(io::Error::other)?;
            if method == "turn/interrupt" {
                break;
            }
            if method == "turn/start" {
                let event = if first {
                    fault.clone()
                } else {
                    json!({"method":"turn/completed","params":{"threadId":THREAD,
                        "turn":{"id":"next-turn","status":"completed"}}})
                };
                wire.send(Message::Text(event.to_string().into()))
                    .await
                    .map_err(io::Error::other)?;
            }
        }
    }
    Ok(trace)
}

async fn call(
    client: &mut BufReader<UnixStream>,
    id: i64,
    method: &str,
    params: &Value,
) -> io::Result<Value> {
    let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    client
        .get_mut()
        .write_all(format!("{request}\n").as_bytes())
        .await?;
    let mut line = String::new();
    client.read_line(&mut line).await?;
    let reply: Value = serde_json::from_str(&line)?;
    if reply.get("id") != Some(&json!(id)) {
        return Err(io::Error::other(format!(
            "unexpected ACP reply to {method}: {reply}"
        )));
    }
    Ok(reply)
}

struct PromptReplies {
    failure: Value,
    reload: Value,
    retry: Value,
}

async fn attached_frontend(stream: UnixStream) -> io::Result<PromptReplies> {
    let mut client = BufReader::new(stream);
    let load = json!({"sessionId":THREAD,"cwd":"/work","mcpServers":[],
        "_meta":{"codex-router/replayHistory":false}});
    let prompt = json!({"sessionId":THREAD,"prompt":[{"type":"text","text":"work"}]});
    for (id, method, params) in [
        (1, "initialize", json!({"protocolVersion":1})),
        (2, "session/load", load.clone()),
    ] {
        let answer = call(&mut client, id, method, &params).await?;
        if answer.get("result").is_none() {
            return Err(io::Error::other(format!("{method} failed: {answer}")));
        }
    }
    let failure = call(&mut client, 3, "session/prompt", &prompt).await?;
    let reload = call(&mut client, 4, "session/load", &load).await?;
    let retry = call(&mut client, 5, "session/prompt", &prompt).await?;
    client.get_mut().shutdown().await?;
    Ok(PromptReplies {
        failure,
        reload,
        retry,
    })
}

async fn prompt_after_error(
    fault: Value,
    confirm_interrupt: bool,
) -> io::Result<(PromptReplies, NativeTrace)> {
    let directory = tempfile::tempdir_in("/tmp")?;
    let socket = directory.path().join("native.sock");
    let listener = UnixListener::bind(&socket)?;
    let (client, server) = UnixStream::pair()?;
    let inputs = AcpConnectionInputs {
        backend_path: socket,
        generation: serde_json::from_value(json!({
            "serviceEpoch":"019f0000-0000-7000-8000-000000000001","generation":1
        }))?,
        schemas: fixture_schemas(),
        stored_sessions: Arc::new(EmptyCatalog),
        holder: Arc::new(TestBindingHolder::default()),
        scratch_scopes: Arc::new(
            crate::recording_scratch_scopes::RecordingScratchScopes::default(),
        ),
        recorder: Arc::new(AcceptingConversationRecorder),
        retired: tokio_util::sync::CancellationToken::new(),
        closing: tokio_util::sync::CancellationToken::new(),
    };
    let ((), replies, trace) = tokio::try_join!(
        Box::pin(serve_acp_connection(server, inputs)),
        Box::pin(attached_frontend(client)),
        Box::pin(native_peer(listener, fault, confirm_interrupt)),
    )?;
    Ok((replies, trace))
}

#[tokio::test]
async fn rejected_interrupt_after_a_prompt_error_blocks_the_next_turn() {
    for fault in [
        invalid_update(),
        json!({"id":901,"method":"item/tool/call","params":{
            "threadId":THREAD,"turnId":TURN,"callId":"call","tool":"fixture","arguments":{}
        }}),
    ] {
        let (replies, trace) = prompt_after_error(fault, false).await.unwrap();

        assert_eq!(trace.interrupt, json!({"threadId":THREAD,"turnId":TURN}));
        assert_eq!(replies.failure["error"]["code"], -32603);
        assert_eq!(
            replies.failure["error"]["data"]["detail"],
            "native prompt receipt projection failed at assistantText"
        );
        assert_eq!(replies.reload["error"]["code"], -32603);
        assert_eq!(
            replies.reload["error"]["message"],
            "Native session setup rejected"
        );
        assert_eq!(replies.retry["error"]["code"], -32600);
        assert_eq!(
            replies.retry["error"]["message"],
            "Session prompt unavailable or already pending"
        );
        assert_eq!(trace.starts, 1);
    }
}

#[tokio::test]
async fn confirmed_interrupt_after_an_invalid_update_allows_reload_and_prompt() {
    let (replies, trace) = prompt_after_error(invalid_update(), true).await.unwrap();

    assert_eq!(trace.interrupt, json!({"threadId":THREAD,"turnId":TURN}));
    assert_eq!(replies.failure["error"]["code"], -32603);
    assert_eq!(
        replies.failure["error"]["data"]["detail"],
        "native prompt receipt projection failed at assistantText"
    );
    assert!(replies.reload.get("result").is_some(), "{}", replies.reload);
    assert_eq!(replies.retry["result"]["stopReason"], "end_turn");
    assert_eq!(trace.starts, 2);
}
