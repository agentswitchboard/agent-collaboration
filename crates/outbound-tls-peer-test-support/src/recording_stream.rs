//! A transport that keeps a copy of the first bytes each side sends.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Enough for every hello of a handshake, including a 1,216-byte hybrid share.
const RECORDED_BYTES_LIMIT: usize = 64 * 1024;

/// The bytes one connection has carried so far, per direction.
#[derive(Clone, Debug, Default)]
pub(crate) struct RecordedBytes {
    inner: Arc<Mutex<RecordedDirections>>,
}

#[derive(Debug, Default)]
struct RecordedDirections {
    from_client: Vec<u8>,
    from_server: Vec<u8>,
}

impl RecordedBytes {
    /// Copies out `(from_client, from_server)`.
    pub(crate) fn snapshot(&self) -> (Vec<u8>, Vec<u8>) {
        let directions = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        (
            directions.from_client.clone(),
            directions.from_server.clone(),
        )
    }

    fn append(&self, from_client: bool, bytes: &[u8]) {
        let mut directions = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let target = if from_client {
            &mut directions.from_client
        } else {
            &mut directions.from_server
        };
        let room = RECORDED_BYTES_LIMIT.saturating_sub(target.len());
        target.extend(bytes.iter().take(room));
    }
}

/// Wraps the server side of a TCP stream: reads are what the client sent,
/// writes are what the server sent.
pub(crate) struct RecordingStream<S> {
    inner: S,
    recorded: RecordedBytes,
}

impl<S> RecordingStream<S> {
    pub(crate) const fn new(inner: S, recorded: RecordedBytes) -> Self {
        Self { inner, recorded }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for RecordingStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let filled_before = buffer.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(context, buffer);
        if let Poll::Ready(Ok(())) = polled
            && let Some(read) = buffer.filled().get(filled_before..)
        {
            self.recorded.append(true, read);
        }
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for RecordingStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(context, bytes);
        if let Poll::Ready(Ok(written)) = polled
            && let Some(sent) = bytes.get(..written)
        {
            self.recorded.append(false, sent);
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}
