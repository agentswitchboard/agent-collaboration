use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;

use super::tests::fixture_snapshot;
use super::*;

#[tokio::test]
async fn operator_connection_refuses_unapproved_signed_peer_with_reason_before_dispatch()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut client, server) = UnixStream::pair()?;
    let (operator_sender, mut operator_receiver) = mpsc::channel(1);
    let mut connection_tasks = tokio::task::JoinSet::new();
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let pre_auth_permit =
        std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
    // Release policy refuses the signed test binary (`dev.shravansunder.test.*`).
    spawn_operator_connection(
        &mut connection_tasks,
        server,
        operator_sender,
        std::time::Duration::from_secs(2),
        OperatorConnectionAdmission {
            pre_auth_permit,
            connection_permits: semaphore,
            own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(),
            peer_tracker: std::sync::Arc::new(
                switchboard_local_peer_auth::PeerVerificationTracker::new(),
            ),
            initial_peer_admitted: None,
        },
    );
    client
        .write_all(&crate::encode_operator_request(&OperatorRequest::Status)?)
        .await?;
    client.shutdown().await?;

    let mut response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.read_to_end(&mut response),
    )
    .await??;
    let frame = crate::decode_operator_frame(&response)?;
    if !matches!(
        frame,
        OperatorFrame::Terminal(terminal)
            if terminal.classification() == TerminalClassification::Failed
                && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
    ) {
        return Err("unapproved peer must receive a Failed terminal refusal".into());
    }
    if operator_receiver.try_recv().is_ok() {
        return Err("refused peer must never reach operator dispatch".into());
    }
    let _completed = connection_tasks.join_next().await;
    Ok(())
}

#[tokio::test]
async fn operator_connection_refuses_silent_unapproved_peer_immediately_without_eof()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut client, server) = UnixStream::pair()?;
    let (operator_sender, mut operator_receiver) = mpsc::channel(1);
    let mut connection_tasks = tokio::task::JoinSet::new();
    let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let pre_auth_permit =
        std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned()?;
    spawn_operator_connection(
        &mut connection_tasks,
        server,
        operator_sender,
        std::time::Duration::from_secs(30),
        OperatorConnectionAdmission {
            pre_auth_permit,
            connection_permits: std::sync::Arc::clone(&connection_permits),
            own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(),
            peer_tracker: std::sync::Arc::new(
                switchboard_local_peer_auth::PeerVerificationTracker::new(),
            ),
            initial_peer_admitted: None,
        },
    );
    // Silent foreign peer writes nothing and does not shut down its write half.
    let mut response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        client.read_to_end(&mut response),
    )
    .await??;
    let frame = crate::decode_operator_frame(&response)?;
    if !matches!(
        frame,
        OperatorFrame::Terminal(terminal)
            if terminal.classification() == TerminalClassification::Failed
                && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
    ) {
        return Err("silent unapproved peer must receive a Failed terminal refusal".into());
    }
    if operator_receiver.try_recv().is_ok() {
        return Err("silent unapproved peer must never reach operator dispatch".into());
    }
    if connection_permits.available_permits() != 1 {
        return Err("silent unapproved peer must not hold an operator connection permit".into());
    }
    let _completed = connection_tasks.join_next().await;
    Ok(())
}

#[tokio::test]
async fn host_sock_answers_status_while_40_silent_foreign_connections_connect()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::io::AsyncBufReadExt as _;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket_path)?;
    let pin = switchboard_local_peer_auth::PinnedTestProgram::current_process(
        switchboard_local_peer_auth::OwnProgram::Router,
    )
    .map_err(|_| std::io::Error::other("signed test binary unavailable"))?;
    let policy = switchboard_local_peer_auth::OwnProgramPolicy::pinned_test(vec![pin]);
    let peer_tracker =
        std::sync::Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new());
    let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
        super::super::OPERATOR_CONNECTION_LIMIT,
    ));
    let pre_auth_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
        super::super::OPERATOR_PRE_AUTH_CONNECTION_LIMIT,
    ));
    let (operator_sender, mut operator_receiver) = mpsc::channel(8);
    let stop = tokio_util::sync::CancellationToken::new();
    let server_stop = stop.clone();
    let server_permits = std::sync::Arc::clone(&connection_permits);
    let accept_task = tokio::spawn(async move {
        let mut connection_tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = server_stop.cancelled() => break,
                completed = connection_tasks.join_next(), if !connection_tasks.is_empty() => {
                    let _ = completed;
                }
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break; };
                    let Ok(pre_auth_permit) =
                        std::sync::Arc::clone(&pre_auth_permits).try_acquire_owned()
                    else {
                        continue;
                    };
                    spawn_operator_connection(
                        &mut connection_tasks,
                        stream,
                        operator_sender.clone(),
                        std::time::Duration::from_secs(30),
                        OperatorConnectionAdmission {
                            pre_auth_permit,
                            connection_permits: std::sync::Arc::clone(&server_permits),
                            own_program_policy: policy.clone(),
                            peer_tracker: std::sync::Arc::clone(&peer_tracker),
                            initial_peer_admitted: None,
                        },
                    );
                }
            }
        }
        connection_tasks.abort_all();
        while connection_tasks.join_next().await.is_some() {}
    });

    let responder = tokio::spawn(async move {
        if let Some(work) = operator_receiver.recv().await {
            let _ = work
                .response
                .send(OperatorFrame::terminal(HostTerminalResponse::new(
                    work.request,
                    TerminalClassification::Ready,
                    fixture_snapshot(),
                    "shared Codex host status".to_owned(),
                )))
                .await;
        }
    });

    let script = r#"
const net = require("node:net");
const path = process.argv[1];
const total = 40;
let connected = 0;
let refused = 0;
const sockets = [];
for (let i = 0; i < total; i += 1) {
  const sock = net.createConnection(path);
  let chunks = "";
  sock.on("connect", () => {
    connected += 1;
    if (connected === total) process.stdout.write("CONNECTED 40\n");
  });
  sock.on("data", (d) => { chunks += d.toString("utf8"); });
  sock.on("end", () => {
    if (chunks.includes("not signed by us")) refused += 1;
    if (refused === total) process.stdout.write("REFUSED 40\n");
  });
  sock.on("error", () => {});
  sockets.push(sock);
}
process.stdin.resume();
process.stdin.on("end", () => {
  for (const s of sockets) s.destroy();
  process.exit(0);
});
"#;
    let mut child = tokio::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&socket_path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut child_stdin = child.stdin.take().ok_or("node stdin")?;
    let child_stdout = child.stdout.take().ok_or("node stdout")?;
    let mut lines = tokio::io::BufReader::new(child_stdout).lines();

    let mut saw_connected = false;
    let mut saw_refused = false;
    let connected_line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
        .await??
        .ok_or("node exited before reporting CONNECTED 40")?;
    if connected_line == "CONNECTED 40" {
        saw_connected = true;
    } else if connected_line == "REFUSED 40" {
        saw_refused = true;
    }

    // Now connect as our own approved process and ask for Status while all 40
    // silent foreign sockets are open in `node`.
    let mut own_client = UnixStream::connect(&socket_path).await?;
    own_client
        .write_all(&crate::encode_operator_request(&OperatorRequest::Status)?)
        .await?;
    own_client.shutdown().await?;
    let mut own_response = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        own_client.read_to_end(&mut own_response),
    )
    .await??;
    let frame = crate::decode_operator_frame(&own_response)?;
    if !matches!(
        frame,
        OperatorFrame::Terminal(terminal)
            if terminal.classification() == TerminalClassification::Ready
                && terminal.request() == &OperatorRequest::Status
    ) {
        return Err("own Status request must succeed while 40 silent foreign peers connect".into());
    }

    while !(saw_connected && saw_refused) {
        let line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
            .await??
            .ok_or("node exited before all 40 foreign peers were refused")?;
        if line == "CONNECTED 40" {
            saw_connected = true;
        } else if line == "REFUSED 40" {
            saw_refused = true;
        }
    }
    if connection_permits.available_permits() != super::super::OPERATOR_CONNECTION_LIMIT {
        return Err("40 silent foreign peers must not hold any operator connection permits".into());
    }

    let _ = child_stdin.shutdown().await;
    drop(child_stdin);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
    let _ = responder.await;
    stop.cancel();
    let _ = accept_task.await;
    Ok(())
}

fn require_developer_id_identity() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let output = std::process::Command::new("/usr/bin/security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()
        .ok();
    if let Some(output) = output
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            if line.contains("Developer ID Application:")
                && line.contains(switchboard_local_peer_auth::SWITCHBOARD_TEAM_ID)
                && let Some((_, rest)) = line.split_once('"')
                && let Some((name, _)) = rest.split_once('"')
            {
                return Ok(Some(name.to_owned()));
            }
        }
    }
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        eprintln!(
            "skipping signed-helper host.sock peer auth test under GITHUB_ACTIONS: no Developer ID certificate"
        );
        return Ok(None);
    }
    Err("no Developer ID certificate".into())
}

#[tokio::test]
async fn operator_connection_refuses_handed_on_connection_at_first_request()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;

    let Some(identity) = require_developer_id_identity()? else {
        return Ok(());
    };
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = root.path().join("host.sock");
    let helper_c = root.path().join("handoff_host_peer.c");
    let helper_bin = root.path().join("handoff_host_peer");
    let empty_plist = root.path().join("empty.plist");
    std::fs::write(
        &empty_plist,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict/></plist>\n",
    )?;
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
    if (argc < 4) return 2;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return 3;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (strlen(argv[1]) >= sizeof(addr.sun_path)) return 4;
    strcpy(addr.sun_path, argv[1]);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 5;
    /* Wait until the test confirms Checkpoint 1 admitted this signed Router process. */
    char go = 0;
    if (read(0, &go, 1) != 1) return 6;
    /* Hand the connected socket on FD 3 to foreign node via exec so Checkpoint 2 checks anew. */
    if (fd != 3) {
        if (dup2(fd, 3) < 0) return 7;
        close(fd);
    }
    int flags = fcntl(3, F_GETFD);
    if (flags >= 0) fcntl(3, F_SETFD, flags & ~FD_CLOEXEC);
    execl("/bin/sh", "sh", "-c", "exec node -e \"$1\" \"$2\"", "sh", argv[2], argv[3], (char *)NULL);
    return 8;
}
"#,
    )?;
    let cc = std::process::Command::new("/usr/bin/cc")
        .arg(&helper_c)
        .arg("-o")
        .arg(&helper_bin)
        .status()?;
    if !cc.success() {
        return Err("cc failed".into());
    }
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
        .status()?;
    if !sign.success() {
        return Err("codesign failed".into());
    }

    let listener = tokio::net::UnixListener::bind(&socket_path)?;
    let (admitted_tx, mut admitted_rx) = tokio::sync::watch::channel(0usize);
    let (operator_sender, mut operator_receiver) = mpsc::channel(4);
    let connection_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
        super::super::OPERATOR_CONNECTION_LIMIT,
    ));
    let pre_auth_permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
        super::super::OPERATOR_PRE_AUTH_CONNECTION_LIMIT,
    ));
    let peer_tracker =
        std::sync::Arc::new(switchboard_local_peer_auth::PeerVerificationTracker::new());
    let server_permits = std::sync::Arc::clone(&connection_permits);
    let accept_task = tokio::spawn(async move {
        let mut connection_tasks = tokio::task::JoinSet::new();
        if let Ok((stream, _)) = listener.accept().await
            && let Ok(pre_auth_permit) = pre_auth_permits.try_acquire_owned()
        {
            spawn_operator_connection(
                &mut connection_tasks,
                stream,
                operator_sender,
                std::time::Duration::from_secs(5),
                OperatorConnectionAdmission {
                    pre_auth_permit,
                    connection_permits: server_permits,
                    own_program_policy: switchboard_local_peer_auth::OwnProgramPolicy::release(),
                    peer_tracker,
                    initial_peer_admitted: Some(admitted_tx),
                },
            );
        }
        while connection_tasks.join_next().await.is_some() {}
    });

    let request_payload =
        String::from_utf8(crate::encode_operator_request(&OperatorRequest::Status)?)?;
    let node_script = r#"
const net = require("node:net");
const sock = new net.Socket({ fd: 3, readable: true, writable: true });
const chunks = [];
sock.on("data", (c) => chunks.push(c));
sock.on("end", () => {
  process.stdout.write(Buffer.concat(chunks));
  process.exit(0);
});
sock.on("error", () => process.exit(0));
sock.end(process.argv[1]);
"#;

    let mut child = tokio::process::Command::new(&helper_bin)
        .arg(&socket_path)
        .arg(node_script)
        .arg(&request_payload)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;

    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        admitted_rx.wait_for(|&count| count >= 1),
    )
    .await??;

    {
        let mut stdin = child.stdin.take().ok_or("helper stdin")?;
        stdin.write_all(b"G").await?;
        stdin.shutdown().await?;
    }

    let output =
        tokio::time::timeout(std::time::Duration::from_secs(5), child.wait_with_output()).await??;
    let frame = crate::decode_operator_frame(&output.stdout)?;
    if !matches!(
        &frame,
        OperatorFrame::Terminal(terminal)
            if terminal.classification() == TerminalClassification::Failed
                && terminal.message() == OPERATOR_PEER_REFUSAL_MESSAGE
                && terminal.request() == &OperatorRequest::Status
    ) {
        return Err(format!(
            "handed-on host.sock connection must be refused at Checkpoint 2, got: {frame:?}"
        )
        .into());
    }
    if operator_receiver.try_recv().is_ok() {
        return Err("handed-on host.sock peer must never reach operator dispatch".into());
    }
    if connection_permits.available_permits() != super::super::OPERATOR_CONNECTION_LIMIT {
        return Err("refused handed-on peer must release its operator permit".into());
    }
    let _ = accept_task.await;
    Ok(())
}
