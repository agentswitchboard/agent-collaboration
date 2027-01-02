//! The caller supplies routing context. A connection never guesses a default server.
use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};
use switchboard_harness_contracts::HarnessSessionId;
use tokio::io::{AsyncRead, AsyncWrite};
use uuid::Uuid;
use workspace_ids::{PersonId, WorkspaceId};

#[derive(Clone, Debug)]
pub enum CodexServerRequest {
    Existing(HarnessSessionId),
    New {
        workspace: Option<WorkspaceId>,
        person: Option<PersonId>,
    },
    Fork {
        source: HarnessSessionId,
    },
}
pub trait AppServerLiveness: Send + Sync {
    fn is_alive(&self) -> bool;
}
pub trait CreationClaim: Send + Sync {
    fn settle(self: Box<Self>, session: &HarnessSessionId);
}
pub struct EmptyClaim;
impl CreationClaim for EmptyClaim {
    fn settle(self: Box<Self>, _: &HarnessSessionId) {}
}
pub struct CodexServer {
    /// Stable for the lifetime of one child, including every replacement socket.
    pub epoch: Uuid,
    pub socket_path: PathBuf,
    pub liveness: Arc<dyn AppServerLiveness>,
    pub claim: Option<Box<dyn CreationClaim>>,
}
#[derive(Debug, thiserror::Error)]
#[error("Codex server unavailable")]
pub struct CodexServerUnavailable;
pub type LookupFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CodexServer, CodexServerUnavailable>> + Send + 'a>>;
pub trait CodexServerLookup: Send + Sync {
    fn server_for(&self, request: CodexServerRequest) -> LookupFuture<'_>;
}
pub trait ByteStream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> ByteStream for T {}
pub type ConnectFuture<'a> =
    Pin<Box<dyn Future<Output = std::io::Result<Box<dyn ByteStream>>> + Send + 'a>>;
pub trait SocketConnector: Send + Sync {
    fn connect<'a>(&'a self, path: &'a std::path::Path) -> ConnectFuture<'a>;
}
#[cfg(unix)]
pub struct UnixConnector;
#[cfg(unix)]
impl SocketConnector for UnixConnector {
    fn connect<'a>(&'a self, path: &'a std::path::Path) -> ConnectFuture<'a> {
        Box::pin(async move {
            let stream: Box<dyn ByteStream> =
                Box::new(tokio::net::UnixStream::connect(path).await?);
            Ok(stream)
        })
    }
}
#[derive(Clone)]
pub struct SessionMcpServer {
    pub name: String,
    pub url: String,
}
pub type LegacyTurnOwner = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

// Launch overrides can contain a private session bearer and must not be logged.
pub struct CodexThreadLaunchConfig {
    pub config: serde_json::Map<String, serde_json::Value>,
    pub approvals_reviewer: String,
}
pub type CodexConfigFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CodexThreadLaunchConfig, ()>> + Send + 'a>>;
pub trait CodexThreadConfigurator: Send + Sync {
    fn configure<'a>(
        &'a self,
        setup: &'a switchboard_harness_contracts::OpenSetup,
    ) -> CodexConfigFuture<'a>;
}

#[derive(Clone)]
pub struct ConnectionInputs {
    pub thread_configurator: Option<Arc<dyn CodexThreadConfigurator>>,
    pub legacy_turn_owned: Option<LegacyTurnOwner>,
    pub mcp_servers: Vec<SessionMcpServer>,
    pub lookup: Arc<dyn CodexServerLookup>,
    pub connector: Arc<dyn SocketConnector>,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
    pub next_id: Arc<dyn Fn() -> Uuid + Send + Sync>,
    pub workspace: Option<WorkspaceId>,
    pub person: Option<PersonId>,
}
impl ConnectionInputs {
    pub(crate) fn new_request(&self) -> CodexServerRequest {
        CodexServerRequest::New {
            workspace: self.workspace.clone(),
            person: self.person.clone(),
        }
    }
}
