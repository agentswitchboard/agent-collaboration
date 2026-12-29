use super::*;
use std::os::unix::fs::PermissionsExt;

#[cfg(target_vendor = "apple")]
#[test]
fn macos_aliases_match_only_whole_root_components() {
    assert_eq!(
        normalize_router_root(Path::new("/var/folders/router")).as_ref(),
        Path::new("/private/var/folders/router")
    );
    for path in [
        "/variable/router",
        "/tmp-other/router",
        "/Users/tmp/router",
        "var/router",
    ] {
        assert_eq!(
            normalize_router_root(Path::new(path)).as_ref(),
            Path::new(path)
        );
    }
}

#[test]
fn router_root_rejects_a_symlink_in_a_user_controlled_component() {
    let temp = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let real = parent.join("real");
    let root = real.join("router");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&real, parent.join("link")).unwrap();

    BrokerSocketPaths::for_router_root(&root).unwrap();
    assert!(BrokerSocketPaths::for_router_root(&parent.join("link/router")).is_err());
}

#[cfg(target_vendor = "apple")]
#[tokio::test]
async fn router_root_under_macos_tmp_binds_in_private_tmp() {
    let temp = tempfile::Builder::new()
        .prefix("broker-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temp.path();
    assert!(root.starts_with("/tmp"));
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();

    let paths = BrokerSocketPaths::for_router_root(root).unwrap();
    assert_eq!(
        paths.broker(),
        root.canonicalize().unwrap().join("broker/broker.sock")
    );
    let _listener = paths.bind("broker.sock").unwrap();
    assert!(
        tokio::net::UnixStream::connect(paths.broker())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn router_root_is_private_and_only_dead_sockets_are_replaced() {
    let temp = tempfile::Builder::new()
        .prefix("b")
        .rand_bytes(5)
        .tempdir_in("/tmp")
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
