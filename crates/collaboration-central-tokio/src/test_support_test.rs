use super::{SIGNIN_SOCKET, socket_root};

/// Darwin's `sun_path` holds 104 bytes including the terminating NUL, so an
/// 87-byte task `TMPDIR` leaves 16 bytes for the fixture's own path.
#[test]
fn a_fixture_socket_adds_seven_bytes_to_tmpdir() {
    // Arrange
    let base = std::env::temp_dir();
    let base = base.as_os_str().to_string_lossy();
    let base_bytes = base.trim_end_matches('/').len();

    // Act
    let root = socket_root().unwrap();
    let socket = root.path().join(SIGNIN_SOCKET);

    // Assert: `/<4 random>/s`, so an 87-byte `TMPDIR` binds at 94 bytes.
    assert_eq!(socket.as_os_str().len(), base_bytes + 7);
}
