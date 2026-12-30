//! Install process signal handlers before publishing the listening address.
use codex_router_proxy::server::LoopbackRouterRuntimeError;
use tokio_util::sync::CancellationToken;

pub(super) struct ServeShutdown {
    token: CancellationToken,
    _signals: tokio::runtime::Runtime,
}

impl ServeShutdown {
    pub(super) fn listen() -> Result<Self, LoopbackRouterRuntimeError> {
        // The synchronous serve command blocks outside the process runtime.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_io()
            .build()
            .map_err(LoopbackRouterRuntimeError::TokioRuntime)?;
        let token = CancellationToken::new();
        let stop = token.clone();
        {
            let _entered = runtime.enter();
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut term = signal(SignalKind::terminate())
                    .map_err(LoopbackRouterRuntimeError::TokioRuntime)?;
                let mut interrupt = signal(SignalKind::interrupt())
                    .map_err(LoopbackRouterRuntimeError::TokioRuntime)?;
                runtime.spawn(async move {
                    tokio::select! {
                        _ = term.recv() => {},
                        _ = interrupt.recv() => {},
                    }
                    stop.cancel();
                });
            }
            #[cfg(not(unix))]
            runtime.spawn(async move {
                if let Err(error) = tokio::signal::ctrl_c().await {
                    tracing::error!(%error, "cannot listen for Ctrl-C");
                }
                stop.cancel();
            });
        }
        Ok(Self {
            token,
            _signals: runtime,
        })
    }

    pub(super) fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}
