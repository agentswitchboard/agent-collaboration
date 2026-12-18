use rustix::net::{RecvAncillaryBuffer, RecvFlags, ReturnFlags, recvmsg};
use std::{
    io,
    mem::MaybeUninit,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, Interest, ReadBuf};
use tokio::net::UnixStream;

#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
const RECEIVE_FLAGS: RecvFlags = RecvFlags::CMSG_CLOEXEC;
#[cfg(not(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
const RECEIVE_FLAGS: RecvFlags = RecvFlags::empty();

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

/// Reads with a control buffer for 64 descriptors. Any received control message
/// or CTRUNC drains and closes the returned descriptors and yields PermissionDenied
/// before exposing payload bytes. If more than 64 descriptors overflow a message
/// on XNU, descriptors outside the returned buffer cannot be closed here.
pub struct BrokerStream(pub(crate) UnixStream);

impl AsyncRead for BrokerStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            ready!(self.0.poll_read_ready(cx))?;
            let read = self.0.try_io(Interest::READABLE, || {
                // recvmsg writes bytes before we can inspect control data. Keep
                // them out of the caller's slice until the message is accepted.
                let mut payload = [0_u8; 4096];
                let limit = buf.remaining().min(payload.len());
                let mut parts = [io::IoSliceMut::new(payload.split_at_mut(limit).0)];
                let mut control = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(64))];
                let mut ancillary = RecvAncillaryBuffer::new(&mut control);
                let message = recvmsg(&self.0, &mut parts, &mut ancillary, RECEIVE_FLAGS)?;
                let received_ancillary = ancillary.drain().count() > 0;
                if received_ancillary || message.flags.contains(ReturnFlags::CTRUNC) {
                    return Err(denied());
                }
                buf.put_slice(payload.get(..message.bytes).ok_or_else(denied)?);
                Ok(())
            });
            match read {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                result => return Poll::Ready(result),
            }
        }
    }
}

impl AsyncWrite for BrokerStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
#[path = "broker_stream_test.rs"]
mod tests;
