//! What a Codex thread of the Router is given each time Codex loads it, new or not.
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
                ours.entry("default_tools_approval_mode".to_owned())
                    .or_insert_with(|| json!("approve"));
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
async fn thread_server_settings(
    codex_home: &Path,
    has: impl Fn(&str) -> bool,
) -> Map<String, Value> {
    let file = codex_home.join("config.toml");
    let configuration = match tokio::fs::read_to_string(&file).await {
        Ok(text) => text.parse().ok(),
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
