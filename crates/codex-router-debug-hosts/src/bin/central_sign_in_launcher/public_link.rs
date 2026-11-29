//! Central's public WebSocket routes on a loopback TCP listener.
use super::launcher_failure::{LauncherFailure, LauncherResult};
use collaboration_central_tokio::{TokioWorkspaceHost, WorkspaceLink};
use std::sync::Arc;
use tokio::{sync::oneshot, task::JoinHandle};

/// Serves `/ws/web`, `/ws/cli` and `/link` on `127.0.0.1` at an OS-chosen port.
pub(super) struct PublicLink {
    origin: String,
    link: WorkspaceLink,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl PublicLink {
    pub(super) async fn start(host: Arc<TokioWorkspaceHost>) -> LauncherResult<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| LauncherFailure::OpenPublicLink)?;
        let address = listener
            .local_addr()
            .map_err(|_| LauncherFailure::OpenPublicLink)?;
        let link = WorkspaceLink::new(host);
        let router = link.router();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        });
        Ok(Self {
            origin: format!("http://{address}"),
            link,
            stop,
            task,
        })
    }

    pub(super) fn origin(&self) -> &str {
        &self.origin
    }

    /// The same order as `TokioWorkspaceServer::shutdown`: tell open sockets
    /// to close, stop accepting, finish serving, then wait for socket tasks.
    pub(super) async fn shutdown(self) -> LauncherResult {
        self.link.begin_shutdown();
        let _ = self.stop.send(());
        let served = self.task.await;
        self.link.shutdown().await;
        match served {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) | Err(_) => Err(LauncherFailure::ClosePublicLink),
        }
    }
}
