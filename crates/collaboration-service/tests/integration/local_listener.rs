use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_runtime::OwnerOnlySocket;
use collaboration_service::ApplicationFixture;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn owned_listener_is_private_and_shutdown_removes_only_its_socket() {
    let private_root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap_or_else(|error| panic!("private root: {error}"));
    let directory = private_root.path().to_owned();
    let socket = directory.join("control.sock");
    let identity = ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000001",
        "00000000-0000-4000-8000-000000000002",
    )
    .unwrap_or_else(|e| panic!("identity: {e}"));
    let served = ServedCollaborationApi::start(&directory, (identity).build())
        .unwrap_or_else(|e| panic!("serve: {e}"));
    assert_eq!(
        std::fs::metadata(&socket)
            .unwrap_or_else(|e| panic!("metadata: {e}"))
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(OwnerOnlySocket::bind(&socket).is_err());
    let client = served
        .client("listener-proof")
        .await
        .unwrap_or_else(|e| panic!("connect: {e}"));
    assert!(
        client
            .list_endpoints()
            .await
            .unwrap_or_else(|e| panic!("list: {e}"))
            .endpoints
            .is_empty()
    );
    served
        .stop()
        .await
        .unwrap_or_else(|e| panic!("service: {e}"));
    assert!(!socket.exists());
}

#[tokio::test]
async fn dropping_old_listener_preserves_replacement_at_same_path() {
    // Arrange
    let private_root = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap_or_else(|error| panic!("private root: {error}"));
    let directory = private_root.path().to_owned();
    let socket = directory.join("control.sock");
    let original = OwnerOnlySocket::bind(&socket).unwrap_or_else(|error| panic!("bind: {error}"));
    // Act: replace only this test-owned socket path while the original handle remains alive.
    std::fs::remove_file(&socket).unwrap_or_else(|error| panic!("unlink fixture: {error}"));
    let replacement = tokio::net::UnixListener::bind(&socket)
        .unwrap_or_else(|error| panic!("replacement: {error}"));
    drop(original);
    // Assert
    assert!(socket.exists());
    assert!(tokio::net::UnixStream::connect(&socket).await.is_ok());
    drop(replacement);
    std::fs::remove_file(&socket).unwrap_or_else(|error| panic!("cleanup socket: {error}"));
}
