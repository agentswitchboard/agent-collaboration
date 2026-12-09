//! A real TCP socket to Central whose writes are decoded into WebSocket frames as the Mac's
//! link driver writes them, each stamped with the injected clock at that write.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use router_clock::ManualClock;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};
use tungstenite::protocol::Role;

use crate::simulated_link::central_receive::{SocketFrameTrace, SocketObserver};

/// The driver's socket: reads pass through; every byte written is observed after the socket
/// accepted it.
pub(super) struct ObservedWrites {
    stream: TcpStream,
    observer: SocketObserver,
}

impl ObservedWrites {
    pub(super) async fn connect(
        address: String,
        trace: SocketFrameTrace,
        clock: Arc<ManualClock>,
    ) -> io::Result<Self> {
        let stream = TcpStream::connect(address).await?;
        let port = stream.local_addr()?.port();
        Ok(Self {
            stream,
            // The Mac is the WebSocket client; its frames are masked as a server reads them.
            observer: SocketObserver::with_role(trace, port, clock, Role::Server),
        })
    }
}

impl AsyncRead for ObservedWrites {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl AsyncWrite for ObservedWrites {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let Self { stream, observer } = self.as_mut().get_mut();
        let result = Pin::new(stream).poll_write(context, bytes);
        if let Poll::Ready(Ok(written)) = result {
            observer.observe(bytes.get(..written).unwrap());
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}
