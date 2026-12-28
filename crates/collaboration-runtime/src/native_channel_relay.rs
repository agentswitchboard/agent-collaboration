//! Bidirectional native carrier forwarding with generation-owned cancellation.
//!
//! A client can be the first to load a thread of the Router, for one that only wants to watch it.
//! Codex remembers no tool servers, so such a load is given the thread's own on its way.
use crate::UnmaterializedThreadHolder;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{io, sync::Arc};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::sync::CancellationToken;

pub const MAX_NATIVE_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Forwards established channels without replaying work. Only a `thread/resume` for a thread of
/// `threads` is decoded; every other payload passes as it is.
/// Each direction retains at most one message while awaiting its destination.
pub async fn relay_native_channels(
    frontend: WebSocketStream<UnixStream>,
    backend: WebSocketStream<UnixStream>,
    retired: CancellationToken,
    threads: Option<Arc<UnmaterializedThreadHolder>>,
) -> io::Result<()> {
    let (refuse, mut refused) = mpsc::channel::<Message>(1);
    let (mut frontend_write, mut frontend_read) = frontend.split();
    let (mut backend_write, mut backend_read) = backend.split();
    let to_backend = async {
        while let Some(frame) = frontend_read.next().await {
            let message = frame.map_err(|_| io::Error::other("native frontend read failed"))?;
            check_message_size(&message)?;
            let message = match &threads {
                Some(threads) => match with_thread_servers(threads, message).await {
                    Ok(message) => message,
                    Err(refusal) => {
                        let _frontend_gone = refuse.send(refusal).await;
                        continue;
                    }
                },
                None => message,
            };
            let closed = matches!(message, Message::Close(_));
            backend_write
                .send(message)
                .await
                .map_err(|_| io::Error::other("native backend write failed"))?;
            if closed {
                break;
            }
        }
        Ok(())
    };
    let to_frontend = async {
        loop {
            let message = tokio::select! {
                Some(refusal) = refused.recv() => refusal,
                frame = backend_read.next() => match frame {
                    Some(frame) => {
                        frame.map_err(|_| io::Error::other("native backend read failed"))?
                    }
                    None => break,
                },
            };
            check_message_size(&message)?;
            let closed = matches!(message, Message::Close(_));
            frontend_write
                .send(message)
                .await
                .map_err(|_| io::Error::other("native frontend write failed"))?;
            if closed {
                break;
            }
        }
        Ok(())
    };
    // Cancelling the losing futures drops both transport halves, including blocked writes.
    tokio::select! {
        _ = retired.cancelled() => Ok(()),
        result = to_backend => result,
        result = to_frontend => result,
    }
}
/// `message` with the tool servers of the thread that it loads. Another message, and a load of a
/// chat that a person opened, stay as they are. The error is the answer to a load that would
/// leave a thread of the Router without its tools.
async fn with_thread_servers(
    threads: &UnmaterializedThreadHolder,
    message: Message,
) -> Result<Message, Message> {
    let Message::Text(text) = &message else {
        return Ok(message);
    };
    if !text.contains("thread/resume") {
        return Ok(message);
    }
    let Ok(mut request) = serde_json::from_str::<Value>(text) else {
        return Ok(message);
    };
    if request.get("method").and_then(Value::as_str) != Some("thread/resume") {
        return Ok(message);
    }
    let Some(thread) = request.pointer("/params/threadId").and_then(Value::as_str) else {
        return Ok(message);
    };
    let servers = match threads.managed_thread_config(thread).await {
        Ok(None) => return Ok(message),
        Ok(Some(servers)) => servers,
        Err(error) => {
            tracing::warn!(thread, %error, "a client's load of a thread was refused: it cannot have its tools");
            let refusal = json!({
                "id": request.get("id"),
                "error": {
                    "code": -32603,
                    "message": format!("the session was not opened, because the Router cannot give it its tools: {error}"),
                },
            });
            return Err(Message::text(refusal.to_string()));
        }
    };
    let Some(params) = request.get_mut("params").and_then(Value::as_object_mut) else {
        return Ok(message);
    };
    merge(
        params.entry("config").or_insert_with(|| json!({})),
        Value::Object(servers),
    );
    Ok(Message::text(request.to_string()))
}

/// Puts `ours` into `theirs`, name by name; what is only in `theirs` stays.
fn merge(theirs: &mut Value, ours: Value) {
    match (theirs, ours) {
        (Value::Object(theirs), Value::Object(ours)) => {
            for (name, value) in ours {
                merge(theirs.entry(name).or_insert(Value::Null), value);
            }
        }
        (theirs, ours) => *theirs = ours,
    }
}

fn check_message_size(message: &Message) -> io::Result<()> {
    if message.len() > MAX_NATIVE_MESSAGE_BYTES {
        Err(io::Error::other("native message exceeds carrier limit"))
    } else {
        Ok(())
    }
}

/// Establishes a generation-scoped relay pair; no native initialize is manufactured.
pub async fn connect_native_relay(
    frontend: UnixStream,
    backend_path: &std::path::Path,
    retired: CancellationToken,
    threads: Option<Arc<UnmaterializedThreadHolder>>,
) -> io::Result<()> {
    let establish = async {
        let backend = UnixStream::connect(backend_path).await?;
        let config = || {
            tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
                .read_buffer_size(8192)
                .max_message_size(Some(MAX_NATIVE_MESSAGE_BYTES))
                .max_frame_size(Some(MAX_NATIVE_MESSAGE_BYTES))
        };
        let (backend, _) =
            tokio_tungstenite::client_async_with_config("ws://localhost/", backend, Some(config()))
                .await
                .map_err(|_| io::Error::other("native backend upgrade failed"))?;
        let frontend = tokio_tungstenite::accept_async_with_config(frontend, Some(config()))
            .await
            .map_err(|_| io::Error::other("native frontend upgrade failed"))?;
        Ok::<_, io::Error>((frontend, backend))
    };
    let pair = tokio::select! {
        _ = retired.cancelled() => return Ok(()),
        result = tokio::time::timeout(std::time::Duration::from_secs(30),establish) => {
            result.map_err(|_|io::Error::other("native relay upgrade timed out"))??
        }
    };
    relay_native_channels(pair.0, pair.1, retired, threads).await
}
