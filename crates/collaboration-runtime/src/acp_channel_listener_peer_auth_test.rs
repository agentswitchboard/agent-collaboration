use super::*;
use codex_acp_adapter::NativeStoredSessions;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "macos")]
fn pinned_current_process_policy(
    program: switchboard_local_peer_auth::OwnProgram,
) -> switchboard_local_peer_auth::OwnProgramPolicy {
    switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![
        switchboard_local_peer_auth::PinnedTestProgram::current_process(program)
            .expect("current test binary must be signed"),
    ])
}

#[cfg(not(target_os = "macos"))]
fn pinned_current_process_policy(
    _program: switchboard_local_peer_auth::OwnProgram,
) -> switchboard_local_peer_auth::OwnProgramPolicy {
    switchboard_local_peer_auth::OwnProgramPolicy::for_current_build()
}

fn bind_test_acp_listener(
    root: &Path,
    policy: switchboard_local_peer_auth::OwnProgramPolicy,
) -> (PathBuf, AcpChannelListener) {
    let socket_path = root.join("codex-acp.sock");
    let listener = AcpChannelListener::bind(
        &socket_path,
        "00000000-0000-4000-8000-000000000001"
            .to_owned()
            .try_into()
            .expect("service id"),
        NativeGenerationGate::default(),
        Arc::new(NativeStoredSessions::new(
            root.to_path_buf(),
            "fixture".into(),
        )),
        Arc::new(crate::UnmaterializedThreadHolder::new()),
        Arc::new(crate::UnavailableConversationOperationRecorder),
        Arc::new(crate::OpenScratchScopes::new()),
    )
    .expect("bind ACP listener")
    .with_own_program_policy(policy);
    (socket_path, listener)
}

const ACP_INITIALIZE_LINE: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1,\"clientCapabilities\":{}}}\n";

#[tokio::test]
async fn acp_listener_admits_pinned_signed_peer_on_first_request() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        pinned_current_process_policy(switchboard_local_peer_auth::OwnProgram::Router),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect ACP socket");
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer
        .write_all(ACP_INITIALIZE_LINE.as_bytes())
        .await
        .expect("write initialize");
    let line = tokio::time::timeout(Duration::from_secs(3), lines.next_line())
        .await
        .expect("initialize timeout")
        .expect("initialize read")
        .expect("initialize response line");
    let response: Value = serde_json::from_str(&line).expect("json response");
    assert_eq!(response["result"]["protocolVersion"], 1);

    drop(writer);
    drop(lines);
    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_refuses_unapproved_signed_identifier_on_first_request() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    // Release policy accepts only the five fixed Switchboard identifiers, never
    // `dev.shravansunder.test.*` even though the test binary carries team 974QD84WVC.
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect ACP socket");
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer
        .write_all(ACP_INITIALIZE_LINE.as_bytes())
        .await
        .expect("write initialize");
    let line = tokio::time::timeout(Duration::from_secs(3), lines.next_line())
        .await
        .expect("refusal timeout")
        .expect("refusal read");
    assert!(
        line.is_none(),
        "unapproved signed identifier must receive EOF with no JSON-RPC response, got: {line:?}"
    );

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_refuses_system_binary_peer_on_first_request() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let mut child = tokio::process::Command::new("/usr/bin/nc")
        .arg("-U")
        .arg(&socket_path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn /usr/bin/nc");
    {
        let mut stdin = child.stdin.take().expect("nc stdin");
        stdin
            .write_all(ACP_INITIALIZE_LINE.as_bytes())
            .await
            .expect("write initialize to nc");
        stdin.shutdown().await.expect("close nc stdin");
    }
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("nc exit timeout")
        .expect("nc output");
    assert!(
        output.stdout.is_empty(),
        "system binary /usr/bin/nc must receive no ACP response, got: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_admits_signed_peer_whose_file_was_removed_after_start() {
    let Some(identity) = crate::local_peer_gate::require_developer_id_identity()
        .expect("no Developer ID certificate")
    else {
        return;
    };
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let helper_c = root.path().join("unlinked_acp_peer.c");
    let helper_bin = root.path().join("unlinked_acp_peer");
    let empty_plist = root.path().join("empty.plist");
    std::fs::write(
        &empty_plist,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict/></plist>\n",
    )
    .expect("write empty plist");
    std::fs::write(
        &helper_c,
        r#"
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    if (unlink(argv[0]) != 0) return 3;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return 4;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (strlen(argv[1]) >= sizeof(addr.sun_path)) return 5;
    strcpy(addr.sun_path, argv[1]);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 6;
    size_t len = strlen(argv[2]);
    if (write(fd, argv[2], len) != (ssize_t)len) return 7;
    char buf[4096];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    if (n <= 0) return 8;
    buf[n] = '\0';
    fputs(buf, stdout);
    fflush(stdout);
    close(fd);
    return 0;
}
"#,
    )
    .expect("write C helper");
    let cc = std::process::Command::new("/usr/bin/cc")
        .arg(&helper_c)
        .arg("-o")
        .arg(&helper_bin)
        .status()
        .expect("compile C helper");
    assert!(cc.success(), "cc failed");
    let sign = std::process::Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--sign",
            &identity,
            "--options",
            "runtime,hard,kill",
            "--timestamp=none",
            "--identifier",
            switchboard_local_peer_auth::OwnProgram::Router.release_identifier(),
            "--entitlements",
        ])
        .arg(&empty_plist)
        .arg(&helper_bin)
        .status()
        .expect("codesign helper");
    assert!(sign.success(), "codesign failed");

    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new(&helper_bin)
            .arg(&socket_path)
            .arg(ACP_INITIALIZE_LINE)
            .output(),
    )
    .await
    .expect("unlinked helper timeout")
    .expect("unlinked helper output");
    assert!(
        !helper_bin.exists(),
        "helper must have removed its own executable file before connecting"
    );
    assert!(
        output.status.success(),
        "unlinked signed peer must still be admitted on codex-acp.sock; status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let first_line = String::from_utf8_lossy(&output.stdout);
    let response: Value =
        serde_json::from_str(first_line.lines().next().expect("response line")).expect("json");
    assert_eq!(response["result"]["protocolVersion"], 1);

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_closes_silent_unapproved_peer_immediately() {
    use tokio::io::AsyncReadExt as _;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let mut stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect ACP socket");
    let mut buf = [0u8; 64];
    let bytes = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
        .await
        .expect("silent unapproved peer must be closed immediately, not held open")
        .expect("read after refusal");
    assert_eq!(
        bytes, 0,
        "silent unapproved peer must receive EOF with 0 bytes"
    );

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_closes_partial_line_unapproved_peer_immediately() {
    use tokio::io::AsyncReadExt as _;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let mut stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect ACP socket");
    // Half a JSON-RPC line with no newline and no write-half shutdown.
    let _ = stream.write_all(b"{\"jsonrpc\":\"2.0\"").await;
    let mut buf = [0u8; 64];
    let bytes = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
        .await
        .expect("partial-line unapproved peer must be closed immediately")
        .expect("read after refusal");
    assert_eq!(
        bytes, 0,
        "partial-line unapproved peer must receive EOF with 0 bytes"
    );

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn acp_listener_refuses_handed_on_connection_at_first_request() {
    let Some(identity) = crate::local_peer_gate::require_developer_id_identity()
        .expect("no Developer ID certificate")
    else {
        return;
    };
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let helper_c = root.path().join("handoff_acp_peer.c");
    let helper_bin = root.path().join("handoff_acp_peer");
    let empty_plist = root.path().join("empty.plist");
    std::fs::write(
        &empty_plist,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict/></plist>\n",
    )
    .expect("write empty plist");
    std::fs::write(
        &helper_c,
        r#"
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return 3;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (strlen(argv[1]) >= sizeof(addr.sun_path)) return 4;
    strcpy(addr.sun_path, argv[1]);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 5;
    /* Wait until the test confirms Checkpoint 1 admitted this signed process. */
    char go = 0;
    if (read(0, &go, 1) != 1) return 6;
    /* Hand the connected socket to /bin/sh via execv so Checkpoint 2 sees the change. */
    if (fd != 3) {
        if (dup2(fd, 3) < 0) return 7;
        close(fd);
    }
    int flags = fcntl(3, F_GETFD);
    if (flags >= 0) fcntl(3, F_SETFD, flags & ~FD_CLOEXEC);
    execl("/bin/sh", "sh", "-c", "printf '%s' \"$1\" >&3; cat <&3", "sh", argv[2], (char *)NULL);
    return 8;
}
"#,
    )
    .expect("write handoff C helper");
    let cc = std::process::Command::new("/usr/bin/cc")
        .arg(&helper_c)
        .arg("-o")
        .arg(&helper_bin)
        .status()
        .expect("compile handoff C helper");
    assert!(cc.success(), "cc failed");
    let sign = std::process::Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--sign",
            &identity,
            "--options",
            "runtime,hard,kill",
            "--timestamp=none",
            "--identifier",
            switchboard_local_peer_auth::OwnProgram::Router.release_identifier(),
            "--entitlements",
        ])
        .arg(&empty_plist)
        .arg(&helper_bin)
        .status()
        .expect("codesign handoff helper");
    assert!(sign.success(), "codesign failed");

    let (admitted_tx, mut admitted_rx) = tokio::sync::watch::channel(0usize);
    let (socket_path, listener) = bind_test_acp_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let listener = listener.with_initial_peer_admitted_watch(admitted_tx);
    let stop = CancellationToken::new();
    let task = tokio::spawn(listener.run(stop.clone()));

    let mut child = tokio::process::Command::new(&helper_bin)
        .arg(&socket_path)
        .arg(ACP_INITIALIZE_LINE)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn handoff helper");

    // Wait deterministically for Checkpoint 1 to admit the signed helper before execv.
    tokio::time::timeout(
        Duration::from_secs(3),
        admitted_rx.wait_for(|&count| count >= 1),
    )
    .await
    .expect("Checkpoint 1 must admit signed helper before handoff")
    .expect("watch channel open");

    {
        let mut stdin = child.stdin.take().expect("helper stdin");
        stdin.write_all(b"G").await.expect("signal handoff");
        stdin.shutdown().await.expect("close stdin");
    }

    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("handed-on /bin/sh must be closed at first request")
        .expect("handoff output");
    assert!(
        output.stdout.is_empty(),
        "handed-on connection must be refused at Checkpoint 2 with no ACP response, got: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    stop.cancel();
    task.await.expect("join").expect("clean stop");
}
