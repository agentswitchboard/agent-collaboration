use super::*;
use crate::broker_transport::FixtureUidAuthenticator;
use axum::serve::Listener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
#[tokio::test]
async fn only_daemons_reach_http_and_partial_headers_time_out() {
    let dir = tempfile::Builder::new()
        .prefix("d")
        .rand_bytes(5)
        .tempdir_in("/tmp")
        .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = BrokerSocketPaths::fixture(&dir.path().canonicalize().unwrap()).unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let bind = |role| {
        DaemonMcpUnixListener::bind(
            &paths,
            Arc::new(FixtureUidAuthenticator(role)),
            clock.clone(),
        )
        .unwrap()
    };
    let mut wrong = bind(BrokerRole::Gateway);
    let mut peer = UnixStream::connect(paths.mcp_session()).await.unwrap();
    tokio::select! {_ = wrong.accept()=>panic!("gateway accepted"), read=peer.read_u8()=>assert!(read.is_err())}
    drop(wrong);
    let mut listener = bind(BrokerRole::Daemon);
    let mut peer = UnixStream::connect(paths.mcp_session()).await.unwrap();
    let (mut socket, ()) = listener.accept().await;
    peer.write_all(b"POST /mcp/session HTTP/1.1\r\n")
        .await
        .unwrap();
    assert_eq!(socket.read_u8().await.unwrap(), b'P');
    clock.advance(Duration::from_secs(5)).unwrap();
    assert_eq!(
        socket.read_u8().await.unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}
