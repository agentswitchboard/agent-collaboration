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
        workspace: WorkspaceId,
        person: PersonId,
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
/// Codex uses only the endpoint name and URL for per-session HTTP MCP.
/// The executable and arguments are never sent to the app-server.
pub struct StdioBridge {
    pub name: String,
    pub url: String,
    pub executable: PathBuf,
    pub arguments: Vec<String>,
}
pub struct ConnectionInputs {
    pub bridge: Option<StdioBridge>,
    pub lookup: Arc<dyn CodexServerLookup>,
    pub connector: Arc<dyn SocketConnector>,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
    pub next_id: Arc<dyn Fn() -> Uuid + Send + Sync>,
    pub workspace: WorkspaceId,
    pub person: PersonId,
}
impl ConnectionInputs {
    pub(crate) fn new_request(&self) -> CodexServerRequest {
        CodexServerRequest::New {
            workspace: self.workspace.clone(),
            person: self.person.clone(),
        }
    }
}
