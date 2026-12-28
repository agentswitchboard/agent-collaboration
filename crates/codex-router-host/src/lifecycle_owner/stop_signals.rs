//! Keep reading stop signals even when the lifecycle owner is waiting for saves.
use std::{io, task::Poll};

use futures_util::stream::{self, Stream, StreamExt};
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

pub(super) struct HostStopSignals {
    pub(super) stop_requested: CancellationToken,
    pub(super) stop_now: CancellationToken,
    listener: AbortOnDropHandle<()>,
}

impl HostStopSignals {
    pub(super) fn listen() -> io::Result<Self> {
        // If notifications arrive together, a terminal hangup must not turn a
        // single explicit stop into two requests.
        let mut signals = [
            (SignalKind::interrupt(), signal(SignalKind::interrupt())?),
            (SignalKind::terminate(), signal(SignalKind::terminate())?),
            (SignalKind::hangup(), signal(SignalKind::hangup())?),
        ];
        let incoming = stream::poll_fn(move |cx| {
            for (kind, signal) in &mut signals {
                if let Poll::Ready(Some(())) = signal.poll_recv(cx) {
                    return Poll::Ready(Some(*kind));
                }
            }
            Poll::Pending
        });
        Ok(Self::spawn(incoming))
    }

    fn spawn(incoming: impl Stream<Item = SignalKind> + Unpin + Send + 'static) -> Self {
        let stop_requested = CancellationToken::new();
        let stop_now = CancellationToken::new();
        let listener = tokio::spawn(watch_stop_signals(
            incoming,
            stop_requested.clone(),
            stop_now.clone(),
        ));
        Self {
            stop_requested,
            stop_now,
            listener: AbortOnDropHandle::new(listener),
        }
    }

    pub(super) async fn close(self) {
        self.listener.abort();
        if let Err(error) = self.listener.await
            && !error.is_cancelled()
        {
            tracing::error!(%error, "Host stop signal listener failed");
        }
    }
}

pub(crate) async fn watch_stop_signals(
    mut incoming: impl Stream<Item = SignalKind> + Unpin,
    stop_requested: CancellationToken,
    stop_now: CancellationToken,
) {
    while let Some(kind) = incoming.next().await {
        if !stop_requested.is_cancelled() {
            stop_requested.cancel();
        } else if kind == SignalKind::interrupt() || kind == SignalKind::terminate() {
            tracing::warn!("second stop request: unsaved records are given up");
            stop_now.cancel();
            return;
        }
    }
}

#[cfg(test)]
#[path = "stop_signals_test.rs"]
mod tests;
