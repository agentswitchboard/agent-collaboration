//! What a Codex thread of the Router is given each time Codex loads it, new or not.
use codex_native_integration::{NativeConnectionError, NativeOperation, NativeProtocolConnection};
use collaboration_protocol::SessionRef;
use collaboration_runtime::NativeControlBackend;
use futures_util::future::BoxFuture;
use std::io;
/// The Router's own tool servers, as Codex's configuration names them. A session that this
/// Router did not create has no credential for them, and gets none.
pub(crate) trait RouterToolsOfThread: Send + Sync {
    fn servers<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, io::Result<Map<String, Value>>>;
}

use acp_client_runtime::{McpHttpServer, McpStdioBridge};
use codex_acp_adapter::RouterThreadServers;
use serde_json::{Map, Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use switchboard_harness_baseline::RouterTools;

/// Codex gives a server that is not ready one second in a new thread's first turn, and then runs
/// the turn without its tools. It waits for a required one, and refuses the thread if it does
/// not come.
const REQUIRED: &str = "required";

/// The Router's tools for its own threads on the shared Codex server.
#[derive(Clone)]
pub(crate) struct CodexThreadTools {
    pub(crate) servers: Vec<McpHttpServer>,
    /// Where the shared Codex server has its configuration.
    pub(crate) codex_home: PathBuf,
    pub(crate) bridge: Option<McpStdioBridge>,
}

impl CodexThreadTools {
    /// The one place that works out a thread's servers, for a new thread and for one that is
    /// loaded again. It reads Codex's configuration now. `None` without the bridge.
    pub(crate) async fn servers_with(&self, token_file: &Path) -> Option<RouterThreadServers> {
        let bridge = self.bridge.as_ref()?;
        let mut settings = thread_server_settings(&self.codex_home, |name| {
            self.servers.iter().any(|server| server.name == name)
        })
        .await;
        for server in &self.servers {
            let ours = settings
                .entry(server.name.clone())
                .or_insert_with(|| json!({}));
            if let Some(ours) = ours.as_object_mut() {
                ours.insert(REQUIRED.to_owned(), json!(true));
                // Workspace connector tools retain their own approval policy.
                if RouterTools::ALL
                    .into_iter()
                    .any(|tools| tools.session_server() == server.name)
                {
                    ours.entry("default_tools_approval_mode".to_owned())
                        .or_insert_with(|| json!("approve"));
                }
            }
        }
        Some(RouterThreadServers {
            grant: None,
            servers: self
                .servers
                .iter()
                .map(|server| server.codex_stdio(bridge, token_file))
                .collect(),
            settings,
        })
    }
}

/// What a thread with the session set needs besides it, on a server with its configuration in
/// `codex_home`: the plain set of that configuration is off, and what the person set on it
/// holds for the session set. `has` tells which servers the thread is given. Nothing for a
/// configuration without the plain set, and for one that cannot be read: Codex says that itself.
pub(crate) async fn thread_server_settings(
    codex_home: &Path,
    has: impl Fn(&str) -> bool,
) -> Map<String, Value> {
    let file = codex_home.join("config.toml");
    let configuration = match tokio::fs::read_to_string(&file).await {
        Ok(text) => match text.parse() {
            Ok(config) => Some(config),
            Err(_) => {
                tracing::warn!(file = %file.display(), "Codex's configuration is not TOML, so a thread can have the Router's tools twice");
                return Map::new();
            }
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Some(toml::Table::new()),
        Err(_) => None,
    };
    let Some(configuration) = configuration else {
        tracing::warn!(
            file = %file.display(),
            "Codex's settings cannot be read, so a thread can have the Router's tools twice"
        );
        return Map::new();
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
