//! Bidirectional native carrier forwarding with generation-owned cancellation.
//!
//! A client can be the first to load a thread of the Router, for one that only wants to watch it.
//! Codex remembers no tool servers, so such a load is given the thread's own on its way.
use crate::UnmaterializedThreadHolder;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use std::{borrow::Cow, io, sync::Arc};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use tokio_util::sync::CancellationToken;

pub const MAX_NATIVE_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Forwards established channels without replaying work. With `threads`, the method of a client's
/// request is read; only a `thread/resume` is decoded whole, and only one for a thread of the
/// Router changes.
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
    if !loads_a_thread(text) {
        return Ok(message);
    }
    let Ok(mut request) = serde_json::from_str::<Value>(text) else {
        return Ok(message);
    };
    let Some(thread) = request.pointer("/params/threadId").and_then(Value::as_str) else {
        return Ok(message);
    };
    let resume = match threads.managed_thread_config(thread).await {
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
    codex_native_integration::set_router_approvals_reviewer(params);
    if let Some(permissions) = resume.permissions {
        params.insert("permissions".to_owned(), Value::String(permissions));
    }
    set_servers(params.entry("config").or_insert(Value::Null), resume.config);
    Ok(Message::text(request.to_string()))
}

/// Reads the method alone, in whatever way JSON spells it, and keeps nothing of the rest.
fn loads_a_thread(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Request<'text> {
        #[serde(borrow)]
        method: Option<Cow<'text, str>>,
    }
    serde_json::from_str::<Request<'_>>(text)
        .is_ok_and(|request| request.method.as_deref() == Some("thread/resume"))
}

const SERVERS: &str = "mcp_servers";

/// Puts the servers of `ours` into the client's settings of a thread. A server of the thread is
/// what the Router says, whole: the client can neither change it nor switch it off. The client's
/// other settings and servers stay.
fn set_servers(theirs: &mut Value, mut ours: Map<String, Value>) {
    if !theirs.is_object() {
        *theirs = json!({});
    }
    let Some(theirs) = theirs.as_object_mut() else {
        return;
    };
    let servers = ours.remove(SERVERS);
    if let Some(profile) = ours.get("default_permissions").and_then(Value::as_str) {
        let prefix = format!("permissions.{profile}");
        let children = format!("{prefix}.");
        theirs.retain(|key, _| key != &prefix && !key.starts_with(&children));
        if let Some(profiles) = theirs.get_mut("permissions").and_then(Value::as_object_mut) {
            profiles.remove(profile);
        }
    }
    theirs.extend(ours);
    let Some(Value::Object(ours)) = servers else {
        return;
    };
    // Codex reads `mcp_servers.<name>.enabled` as one key too.
    theirs.retain(|key, _| {
        let mut path = key.split('.');
        path.next() != Some(SERVERS) || path.next().is_none_or(|name| !ours.contains_key(name))
    });
    match theirs.entry(SERVERS).or_insert(Value::Null) {
        Value::Object(servers) => servers.extend(ours),
        servers => *servers = Value::Object(ours),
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

#[cfg(test)]
#[path = "native_channel_relay_test.rs"]
mod tests;
