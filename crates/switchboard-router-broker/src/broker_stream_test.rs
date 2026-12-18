use super::BrokerStream;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use std::{io, mem::MaybeUninit, os::fd::AsFd};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

#[tokio::test]
async fn plain_payload_reaches_the_reader_unchanged() {
    let (mut peer, socket) = UnixStream::pair().unwrap();
    let mut reader = BrokerStream(socket);
    let payload = b"plain broker bytes";
    peer.write_all(payload).await.unwrap();

    let mut received = [0; 18];
    reader.read_exact(&mut received).await.unwrap();
    assert_eq!(&received, payload);
}

fn open_fd_count() -> io::Result<usize> {
    let directory = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    std::fs::read_dir(directory)?.try_fold(0, |count, entry| entry.map(|_| count + 1))
}

#[tokio::test]
async fn scm_rights_is_denied_without_delivering_payload_or_leaking_a_descriptor() {
    let (peer, socket) = UnixStream::pair().unwrap();
    let mut reader = BrokerStream(socket);
    let (dummy, _other_end) = std::os::unix::net::UnixStream::pair().unwrap();
    let rights = [dummy.as_fd()];
    let mut control = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut control);
    assert!(ancillary.push(SendAncillaryMessage::ScmRights(&rights)));
    let payload = b"with rights";
    let mut received = [0xa5; 32];
    let before = open_fd_count().unwrap();

    let sent = sendmsg(
        &peer,
        &[io::IoSlice::new(payload)],
        &mut ancillary,
        SendFlags::empty(),
    )
    .unwrap();
    assert_eq!(sent, payload.len());
    let result = reader.read(&mut received).await;
    let after = open_fd_count().unwrap();
    eprintln!("SCM_RIGHTS read {result:?}, open descriptors before {before}, after {after}");

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(received, [0xa5; 32], "rejected payload reached the caller");
    assert_eq!(after, before, "received descriptor was left open");
}
