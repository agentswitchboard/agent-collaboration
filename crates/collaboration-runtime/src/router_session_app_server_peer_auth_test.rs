use super::test_support::ScriptedSessionBackend;
use super::*;
use collaboration_contracts::{SessionCommandPort, SessionEventHub};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio_tungstenite::{client_async, tungstenite::Message};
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

fn bind_test_router_session_listener(
    root: &std::path::Path,
    policy: switchboard_local_peer_auth::OwnProgramPolicy,
) -> (std::path::PathBuf, RouterSessionAppServerListener) {
    let socket_path = root.join("claude.sock");
    let backend = ScriptedSessionBackend::new().expect("scripted backend");
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor().expect("actor"),
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let listener = RouterSessionAppServerListener::bind(&socket_path, context)
        .expect("bind router-session listener")
        .with_own_program_policy(policy);
    (socket_path, listener)
}

#[tokio::test]
async fn router_session_app_server_admits_pinned_gateway_peer() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_router_session_listener(
        root.path(),
        pinned_current_process_policy(switchboard_local_peer_auth::OwnProgram::Gateway),
    );
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let stream = UnixStream::connect(&socket_path)
        .await
        .expect("connect router-session socket");
    let (mut client, _) = client_async("ws://localhost/rpc", stream)
        .await
        .expect("ws handshake");
    client
        .send(Message::Text(
            json!({"id": 1, "method": "initialize", "params": {}})
                .to_string()
                .into(),
        ))
        .await
        .expect("send initialize");
    let response_text = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(frame) = client.next().await {
            if let Message::Text(text) = frame.expect("ws frame") {
                return text.to_string();
            }
        }
        panic!("closed before initialize response")
    })
    .await
    .expect("initialize timeout");
    let response: Value = serde_json::from_str(&response_text).expect("json");
    assert_eq!(response["id"], 1);
    assert!(
        response.get("result").is_some(),
        "expected initialize result: {response}"
    );

    drop(client);
    stop.cancel();
    running.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
async fn assert_ws_refused_before_handshake(
    policy: switchboard_local_peer_auth::OwnProgramPolicy,
    label: &str,
) {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_router_session_listener(root.path(), policy);
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let stream = UnixStream::connect(&socket_path)
        .await
        .expect("connect router-session socket");
    let handshake = tokio::time::timeout(
        Duration::from_secs(3),
        client_async("ws://localhost/rpc", stream),
    )
    .await
    .expect("handshake refusal timeout");
    assert!(
        handshake.is_err(),
        "{label} must be refused before HTTP 101 WebSocket handshake"
    );

    stop.cancel();
    running.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_refuses_non_app_switchboard_program() {
    // Collaboration is one of our five signed programs, but router-sessions/*.sock
    // admits only Gateway and Daemon (`OwnProgram::APP_PROGRAMS`).
    assert_ws_refused_before_handshake(
        pinned_current_process_policy(switchboard_local_peer_auth::OwnProgram::Collaboration),
        "non-app Switchboard program (Collaboration)",
    )
    .await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_refuses_unapproved_signed_identifier() {
    assert_ws_refused_before_handshake(
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
        "unapproved signed test identifier",
    )
    .await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_refuses_system_binary_peer() {
    use tokio::io::AsyncWriteExt as _;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_router_session_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let mut wire = Vec::new();
    wire.extend_from_slice(
        b"GET /rpc HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
    );
    let payload = br#"{"id":1,"method":"initialize","params":{}}"#;
    let mask = [0x11_u8, 0x22, 0x33, 0x44];
    wire.push(0x81);
    wire.push(0x80 | u8::try_from(payload.len()).expect("short payload"));
    wire.extend_from_slice(&mask);
    for (index, byte) in payload.iter().enumerate() {
        wire.push(byte ^ mask[index % 4]);
    }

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
        stdin.write_all(&wire).await.expect("write ws request");
        stdin.shutdown().await.expect("close nc stdin");
    }
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("nc exit timeout")
        .expect("nc output");
    assert!(
        output.stdout.is_empty(),
        "system binary /usr/bin/nc must receive neither 101 nor Pong nor JSON-RPC bytes, got: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    stop.cancel();
    running.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_closes_silent_unapproved_peer_before_handshake() {
    use tokio::io::AsyncReadExt as _;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_router_session_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let mut stream = UnixStream::connect(&socket_path)
        .await
        .expect("connect router-session socket");
    let mut buf = [0u8; 64];
    let bytes = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf))
        .await
        .expect("silent unapproved peer must be closed immediately before handshake")
        .expect("read after refusal");
    assert_eq!(bytes, 0, "silent unapproved peer must receive 0 bytes");

    stop.cancel();
    running.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_refuses_ws_upgrade_and_ping_without_101_or_pong() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("tempdir");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private dir");
    let (socket_path, listener) = bind_test_router_session_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let mut wire = Vec::new();
    wire.extend_from_slice(
        b"GET /rpc HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
    );
    // Masked WebSocket Ping frame ("ping").
    let payload = b"ping";
    let mask = [0x11_u8, 0x22, 0x33, 0x44];
    wire.push(0x89);
    wire.push(0x80 | u8::try_from(payload.len()).expect("short ping"));
    wire.extend_from_slice(&mask);
    for (index, byte) in payload.iter().enumerate() {
        wire.push(byte ^ mask[index % 4]);
    }

    let mut stream = UnixStream::connect(&socket_path)
        .await
        .expect("connect router-session socket");
    let _ = stream.write_all(&wire).await;
    // Keep write half open (do NOT shut down) to prove server closes without waiting.
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut response))
        .await
        .expect("unapproved WS upgrade + Ping must close immediately")
        .expect("read refusal EOF");
    assert!(
        response.is_empty(),
        "unapproved peer must receive no 101 and no Pong, got: {:?}",
        String::from_utf8_lossy(&response)
    );

    stop.cancel();
    running.await.expect("join").expect("clean stop");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn router_session_app_server_refuses_handed_on_connection_at_first_request() {
    use tokio::io::AsyncWriteExt as _;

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
    let helper_c = root.path().join("handoff_ws_peer.c");
    let helper_bin = root.path().join("handoff_ws_peer");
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
    /* Wait until the test confirms Checkpoint 1 admitted this signed Gateway process. */
    char go = 0;
    if (read(0, &go, 1) != 1) return 6;
    /* Hand the connected socket on FD 3 to foreign node via exec so Checkpoint 2 checks anew. */
    if (fd != 3) {
        if (dup2(fd, 3) < 0) return 7;
        close(fd);
    }
    int flags = fcntl(3, F_GETFD);
    if (flags >= 0) fcntl(3, F_SETFD, flags & ~FD_CLOEXEC);
    execl("/bin/sh", "sh", "-c", "exec node -e \"$1\"", "sh", argv[2], (char *)NULL);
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
            switchboard_local_peer_auth::OwnProgram::Gateway.release_identifier(),
            "--entitlements",
        ])
        .arg(&empty_plist)
        .arg(&helper_bin)
        .status()
        .expect("codesign handoff helper");
    assert!(sign.success(), "codesign failed");

    let node_script = r#"
const net = require("node:net");
const sock = new net.Socket({ fd: 3, readable: true, writable: true });
const upgrade =
  "GET /rpc HTTP/1.1\r\n" +
  "Host: localhost\r\n" +
  "Upgrade: websocket\r\n" +
  "Connection: Upgrade\r\n" +
  "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n" +
  "Sec-WebSocket-Version: 13\r\n\r\n";
const payload = Buffer.from(JSON.stringify({ id: 1, method: "initialize", params: {} }));
const mask = Buffer.from([0x11, 0x22, 0x33, 0x44]);
const frame = Buffer.alloc(2 + 4 + payload.length);
frame[0] = 0x81;
frame[1] = 0x80 | payload.length;
mask.copy(frame, 2);
for (let i = 0; i < payload.length; i += 1) frame[6 + i] = payload[i] ^ mask[i % 4];
let buf = Buffer.alloc(0);
let upgraded = false;
sock.on("data", (chunk) => {
  buf = Buffer.concat([buf, chunk]);
  if (!upgraded) {
    const idx = buf.indexOf("\r\n\r\n");
    if (idx !== -1) {
      const header = buf.subarray(0, idx).toString("utf8");
      if (header.includes("101 Switching Protocols")) {
        process.stdout.write("GOT_101\n");
      }
      upgraded = true;
      buf = buf.subarray(idx + 4);
      sock.write(frame);
    }
  }
  if (upgraded && buf.length > 0) {
    process.stdout.write(buf.toString("utf8"));
    buf = Buffer.alloc(0);
  }
});
sock.on("end", () => process.exit(0));
sock.on("error", () => process.exit(0));
sock.write(upgrade);
"#;

    let (admitted_tx, mut admitted_rx) = tokio::sync::watch::channel(0usize);
    let (socket_path, listener) = bind_test_router_session_listener(
        root.path(),
        switchboard_local_peer_auth::OwnProgramPolicy::release(),
    );
    let listener = listener.with_initial_peer_admitted_watch(admitted_tx);
    let stop = CancellationToken::new();
    let running = tokio::spawn(listener.run(stop.clone()));

    let mut child = tokio::process::Command::new(&helper_bin)
        .arg(&socket_path)
        .arg(node_script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn handoff helper");

    // Wait deterministically for Checkpoint 1 to admit the signed Gateway helper before exec.
    tokio::time::timeout(
        Duration::from_secs(3),
        admitted_rx.wait_for(|&count| count >= 1),
    )
    .await
    .expect("Checkpoint 1 must admit signed Gateway helper before handoff")
    .expect("watch channel open");

    {
        let mut stdin = child.stdin.take().expect("helper stdin");
        stdin.write_all(b"G").await.expect("signal handoff");
        stdin.shutdown().await.expect("close stdin");
    }

    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("handed-on router-sessions connection must close at Checkpoint 2")
        .expect("handoff output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("GOT_101"),
        "expected Checkpoint 1 to pass and reach WebSocket upgrade before Checkpoint 2: {stdout}"
    );
    assert!(
        !stdout.contains("\"result\""),
        "handed-on connection must be refused at Checkpoint 2 with no JSON-RPC result, got: {stdout}"
    );

    stop.cancel();
    running.await.expect("join").expect("clean stop");
}
