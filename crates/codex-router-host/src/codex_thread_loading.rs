//! A thread is loaded on its account's server before anybody works on it there. A server that
//! was just started has none loaded, and only a load can give a thread the Router's tools.
use codex_native_integration::{NativeConnectionError, NativeOperation, NativeProtocolConnection};
use collaboration_protocol::SessionRef;
use collaboration_runtime::NativeControlBackend;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};
use std::io;

/// The Router's own tool servers, as Codex's configuration names them. A session that this
/// Router did not create has no credential for them, and gets none.
pub(crate) trait RouterToolsOfThread: Send + Sync {
    fn servers<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, io::Result<Map<String, Value>>>;
}

/// Load the thread unless its server has it. A loaded one keeps the tools it was given.
pub(crate) async fn load_thread(
    backend: &NativeControlBackend,
    session: &SessionRef,
    tools: Option<&dyn RouterToolsOfThread>,
) -> Result<(), String> {
    let unavailable = |_| "the account's Codex server ended meanwhile".to_owned();
    let admission = backend.gate.acquire().map_err(|error| error.to_string())?;
    let schemas = admission
        .schemas()
        .ok_or_else(|| "this version of Codex speaks an unknown protocol".to_owned())?;
    let thread = String::from(session.session_id.clone());
    let mut server = NativeProtocolConnection::connect(admission.backend_path())
        .await
        .map_err(unavailable)?;
    let read = json!({"threadId":thread,"includeTurns":false});
    let status = server
        .request_validated(&schemas, NativeOperation::ReadThread, read)
        .await;
    match status {
        Ok(read) => {
            let status = read.pointer("/thread/status/type").and_then(Value::as_str);
            if status != Some("notLoaded") {
                return Ok(());
            }
        }
        // It answers some threads that it has not loaded with an error.
        Err(NativeConnectionError::Rejected { .. }) => {}
        Err(error) => return Err(unavailable(error)),
    }
    let tools = match tools {
        None => Map::new(),
        Some(tools) => tools.servers(session).await.map_err(|error| {
            format!("the Router's tools for this session are not ready: {error}")
        })?,
    };
    let mut load = json!({"threadId":thread});
    if !tools.is_empty()
        && let Some(load) = load.as_object_mut()
    {
        load.insert("config".to_owned(), json!({"mcp_servers":tools}));
    }
    match server
        .request_validated(&schemas, NativeOperation::ResumeThread, load)
        .await
    {
        Ok(_) => Ok(()),
        Err(NativeConnectionError::Rejected { code }) => Err(format!(
            "Codex could not load this session (code {code}). Its account may not have it any more"
        )),
        Err(error) => Err(unavailable(error)),
    }
}
