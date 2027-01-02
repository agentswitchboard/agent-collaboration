//! What a Codex thread of the Router is given each time Codex loads it, new or not.
use acp_client_runtime::McpHttpServer;
use codex_acp_adapter::RouterThreadServers;
use codex_app_server_harness::{
    CodexConfigFuture, CodexThreadConfigurator, CodexThreadLaunchConfig, OpenAccess, OpenSetup,
};
use collaboration_protocol::RouterAccess;
use serde_json::{Map, Value};
use std::{io::ErrorKind, path::PathBuf};
use switchboard_harness_baseline::RouterTools;

/// The Router's tools for its own threads on the shared Codex server.
#[derive(Clone)]
pub(crate) struct CodexThreadTools {
    pub(crate) servers: Vec<McpHttpServer>,
    pub(crate) codex_home: PathBuf,
}

impl CodexThreadTools {
    pub(crate) async fn servers_with_bearer(&self, bearer_token: &str) -> RouterThreadServers {
        RouterThreadServers::with_bearer(
            &self.servers,
            bearer_token,
            self.thread_server_settings().await,
        )
    }

    /// Disable a plain entry only when this thread is given its session equivalent.
    async fn thread_server_settings(&self) -> Map<String, Value> {
        let file = self.codex_home.join("config.toml");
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
            if !self
                .servers
                .iter()
                .any(|server| server.name == tools.session_server())
            {
                settings.remove(tools.session_server());
                settings.remove(tools.plain_server());
            }
        }
        settings
    }
}
impl CodexThreadConfigurator for CodexThreadTools {
    fn configure<'a>(&'a self, setup: &'a OpenSetup) -> CodexConfigFuture<'a> {
        Box::pin(async move {
            let access = match setup.requested_access {
                Some(OpenAccess::WorkspaceWrite) => RouterAccess::WorkspaceWrite,
                Some(OpenAccess::WriteRestricted) | None => RouterAccess::WriteRestricted,
            };
            let auth = setup.mcp_session_auth.as_ref().ok_or(())?;
            let servers = self.servers_with_bearer(auth.bearer_token()).await;
            let config = servers
                .native_launch_config(
                    access,
                    &setup.cwd,
                    setup.scratch_folder.as_deref(),
                    &setup.work_roots.roots,
                )
                .await
                .map_err(|_| ())?;
            Ok(CodexThreadLaunchConfig {
                config,
                approvals_reviewer: codex_native_integration::ROUTER_APPROVALS_REVIEWER.into(),
            })
        })
    }
}
