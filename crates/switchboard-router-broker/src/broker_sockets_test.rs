use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn router_root_is_private_and_only_dead_sockets_are_replaced() {
    let temp = tempfile::Builder::new()
        .prefix("b")
        .rand_bytes(5)
        .tempdir()
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(BrokerSocketPaths::for_router_root(&root).is_err());
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let paths = BrokerSocketPaths::for_router_root(&root).unwrap();
    assert_eq!(paths.mcp_session(), root.join("broker/mcp-session.sock"));
    std::fs::write(paths.broker(), b"keep").unwrap();
    assert!(paths.bind("broker.sock").is_err());
    assert_eq!(std::fs::read(paths.broker()).unwrap(), b"keep");
    drop(UnixListener::bind(paths.mint()).unwrap());
    let live = paths.bind("mint.sock").unwrap();
    assert!(paths.bind("mint.sock").is_err());
    assert!(tokio::net::UnixStream::connect(paths.mint()).await.is_ok());
    assert_eq!(
        std::fs::metadata(paths.mint())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    drop(live);
    assert!(!paths.mint().exists());
}
