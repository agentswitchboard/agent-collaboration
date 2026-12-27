//! A thread is loaded on its account's server before anybody works on it there. A server that
//! was just started has none loaded, and only a load can give a thread the Router's tools.
use codex_native_integration::{NativeConnectionError, NativeOperation, NativeProtocolConnection};
use collaboration_protocol::SessionRef;
use collaboration_runtime::NativeControlBackend;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value, json};
use std::{io, path::Path};
use switchboard_harness_baseline::RouterTools;

/// The Router's own tool servers, as Codex's configuration names them. A session that this
/// Router did not create has no credential for them, and gets none.
pub(crate) trait RouterToolsOfThread: Send + Sync {
    fn servers<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, io::Result<Map<String, Value>>>;
}

/// What a thread with the session set needs besides it, on a server with its configuration in
/// `codex_home`: the plain set of that configuration is off, and the Router's own tools run
/// without a question unless the person holds them back. `has` tells which servers the thread
/// is given. Nothing for a configuration without the plain set, and for one that cannot be
/// read: Codex says that itself.
pub(crate) async fn thread_server_settings(
    codex_home: &Path,
    has: impl Fn(&str) -> bool,
) -> Map<String, Value> {
    let path = codex_home.join("config.toml");
    let configuration: toml::Table = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text.parse().unwrap_or_else(|_| {
            tracing::warn!(path = %path.display(), "Codex's configuration is not TOML; the thread starts without what it says of the Router's tools");
            toml::Table::new()
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Codex's configuration cannot be read; the thread starts without what it says of the Router's tools");
            toml::Table::new()
        }
    };
    let mut settings = switchboard_harness_baseline::codex_thread_servers(&configuration);
    for tools in RouterTools::ALL {
        if !has(tools.session_server()) {
            settings.remove(tools.session_server());
            settings.remove(tools.plain_server());
        }
    }
    settings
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
    let mut tools = tools;
    if !tools.is_empty() {
        let settings =
            thread_server_settings(&backend.codex_home, |name| tools.contains_key(name)).await;
        for (name, added) in settings {
            let server = tools
                .entry(name)
                .or_insert_with(|| Value::Object(Map::new()));
            if let (Value::Object(server), Value::Object(added)) = (server, added) {
                server.extend(added);
            }
        }
    }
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

#[cfg(test)]
#[path = "codex_thread_loading_test.rs"]
mod tests;
