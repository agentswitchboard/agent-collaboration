//! Daemon-only HTTP/1.1 transport. A connection slot covers peer verification,
//! header parsing and the entire response, including a long-lived SSE stream.
use crate::{
    BrokerRole,
    broker_sockets::{BoundSocket, BrokerSocketPaths},
    broker_stream::BrokerStream,
    peer_authentication::LocalPeerAuthenticator,
    rate_limiter::AcceptRateLimiter,
};
use router_clock::RuntimeClock;
use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};

pub struct DaemonMcpUnixListener {
    socket: BoundSocket,
    auth: Arc<dyn LocalPeerAuthenticator>,
    clock: Arc<dyn RuntimeClock>,
    slots: Arc<Semaphore>,
    bucket: AcceptRateLimiter,
    authenticating: JoinSet<io::Result<DaemonHttpStream>>,
}
impl DaemonMcpUnixListener {
    pub fn bind(
        paths: &BrokerSocketPaths,
        auth: Arc<dyn LocalPeerAuthenticator>,
        clock: Arc<dyn RuntimeClock>,
    ) -> io::Result<Self> {
        Ok(Self {
            socket: paths.bind("mcp-session.sock")?,
            auth,
            slots: Arc::new(Semaphore::new(32)),
            bucket: AcceptRateLimiter::daemon_bucket(clock.clone()),
            clock,
            authenticating: JoinSet::new(),
        })
    }
}
impl axum::serve::Listener for DaemonMcpUnixListener {
    type Io = DaemonHttpStream;
    type Addr = ();
    fn local_addr(&self) -> io::Result<()> {
        self.socket.listener.local_addr().map(|_| ())
    }
    async fn accept(&mut self) -> (Self::Io, ()) {
        loop {
            let accepted = tokio::select! {
                biased;
                result = self.authenticating.join_next(), if !self.authenticating.is_empty() => {
                    if let Some(Ok(Ok(stream))) = result { return (stream, ()); }
                    continue;
                }
                accepted = self.socket.listener.accept() => accepted,
            };
            let Ok((socket, _)) = accepted else {
                self.clock.sleep_for(Duration::from_millis(50)).await;
                continue;
            };
            let Ok(slot) = self.slots.clone().try_acquire_owned() else {
                continue;
            };
            if !self.bucket.admit() {
                continue;
            }
            let auth = self.auth.clone();
            let clock = self.clock.clone();
            let deadline = clock.monotonic_now().after(Duration::from_secs(5));
            self.authenticating.spawn_blocking(move || {
                if auth.authenticate(&socket)? != BrokerRole::Daemon {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                if clock.monotonic_now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Ok(DaemonHttpStream {
                    socket: BrokerStream(socket),
                    _slot: slot,
                    tail: 0,
                    deadline: Some(Box::pin(async move { clock.sleep_until(deadline).await })),
                })
            });
        }
    }
}

pub struct DaemonHttpStream {
    socket: BrokerStream,
    _slot: OwnedSemaphorePermit,
    tail: u32,
    deadline: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}
impl AsyncRead for DaemonHttpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(timer) = &mut self.deadline
            && timer.as_mut().poll(cx).is_ready()
        {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        let offset = buf.filled().len();
        std::task::ready!(Pin::new(&mut self.socket).poll_read(cx, buf))?;
        if self.deadline.is_some() {
            for byte in buf.filled().iter().skip(offset) {
                self.tail = (self.tail << 8) | u32::from(*byte);
                if self.tail == u32::from_be_bytes(*b"\r\n\r\n") {
                    self.deadline = None;
                    break;
                }
            }
        }
        Poll::Ready(Ok(()))
    }
}
impl AsyncWrite for DaemonHttpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}
#[cfg(test)]
#[path = "daemon_mcp_listener_test.rs"]
mod tests;
