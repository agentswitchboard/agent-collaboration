use super::*;
use codex_router_host::{HostInstanceLock, InstanceAcquireError};

#[test]
fn stop_parses_default_and_explicit_router_roots() {
    let default = HostCommand::parse(vec![OsString::from("stop")]).expect("stop command");
    assert!(!default.runs_foreground());
    assert_eq!(default.router_root(), None);
    for arguments in [
        ["stop", "--router-root", "/tmp/stop-fixture"],
        ["--router-root", "/tmp/stop-fixture", "stop"],
    ] {
        let command =
            HostCommand::parse(arguments.map(OsString::from).to_vec()).expect("explicit stop root");
        assert!(!command.runs_foreground());
        assert_eq!(command.router_root(), Some(Path::new("/tmp/stop-fixture")));
    }
}

#[tokio::test]
async fn stop_absent_host_succeeds_without_creating_router_state() {
    let directory = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let root = directory.path().join("absent-router");
    let command = HostCommand::parse(vec![
        "stop".into(),
        "--router-root".into(),
        root.as_os_str().to_owned(),
    ])
    .expect("stop command");
    let mut output = Vec::new();
    run_host_command(&mut output, command, &CliContext::new(vec![]), None)
        .await
        .expect("idempotent stop");
    assert_eq!(String::from_utf8(output).unwrap(), "Host is not running.\n");
    assert!(!root.exists());
}

#[tokio::test]
async fn stop_does_not_report_absent_while_an_owner_holds_the_lock() {
    let directory = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let paths = HostCoordinationPaths::for_router_root(directory.path());
    let _owner = HostInstanceLock::acquire(&paths).expect("retained owner");
    let command = HostCommand::parse(vec![
        "stop".into(),
        "--router-root".into(),
        directory.path().as_os_str().to_owned(),
    ])
    .expect("stop command");
    let mut output = Vec::new();
    let error = run_host_command(&mut output, command, &CliContext::new(vec![]), None)
        .await
        .expect_err("unreachable owner must not be called absent");
    assert!(error.to_string().contains("lock"), "{error}");
    assert!(output.is_empty());
    assert!(matches!(
        HostInstanceLock::acquire(&paths),
        Err(InstanceAcquireError::AlreadyRunning)
    ));
}

#[tokio::test]
async fn stop_times_out_without_claiming_success_or_signalling_an_unresponsive_peer() {
    use tokio::io::AsyncReadExt;

    let directory = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let paths = HostCoordinationPaths::for_router_root(directory.path());
    let _owner = HostInstanceLock::acquire(&paths).expect("retained owner");
    let listener = tokio::net::UnixListener::bind(directory.path().join("host.sock"))
        .expect("operator fixture");
    let command = HostCommand::parse(vec![
        "stop".into(),
        "--router-root".into(),
        directory.path().as_os_str().to_owned(),
    ])
    .expect("stop command");
    let operation = tokio::spawn(async move {
        let mut output = Vec::new();
        let result = run_host_command(&mut output, command, &CliContext::new(vec![]), None).await;
        (result, output)
    });
    let (mut connection, _) = listener.accept().await.expect("stop connection");
    let mut request = Vec::new();
    connection
        .read_to_end(&mut request)
        .await
        .expect("complete stop request");
    assert!(!request.is_empty());
    // The fixture has received the request but deliberately keeps its process alive.
    let (result, output) = operation.await.expect("command task");
    let error = result.expect_err("peer did not exit");
    assert!(error.to_string().contains("did not exit"), "{error}");
    assert!(output.is_empty());
}

tokio::task_local! {
    pub(super) static EXIT_WAIT: std::sync::Arc<tokio::sync::Barrier>;
}

#[tokio::test]
async fn operator_stop_late_accept_verifies_the_caller_until_the_command_ends() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let _owner = HostInstanceLock::acquire(&paths).unwrap();
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).unwrap();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let stop = EXIT_WAIT.scope(
        barrier.clone(),
        host_stop::stop_host(&paths, STATUS_REQUEST_DEADLINE),
    );
    tokio::pin!(stop);
    // The command has already written and half-closed by the time it observes exit.
    tokio::select! {
        _ = barrier.wait() => {}
        _ = &mut stop => panic!("command ended before observing the Host"),
    }
    let (mut peer, _) = listener.accept().await.unwrap();
    let credentials = peer
        .peer_cred()
        .expect("late accept must identify the caller");
    assert_eq!(credentials.uid(), nix::unistd::getuid().as_raw());
    assert_eq!(credentials.pid(), Some(nix::unistd::getpid().as_raw()));
    let mut request = Vec::new();
    peer.read_to_end(&mut request).await.unwrap();
    assert_eq!(
        codex_router_host::decode_operator_request(&request).unwrap(),
        OperatorRequest::StopHost
    );
    // Linux can retain peer credentials even after close. A write proves that
    // the read half still exists, independently of the credential result.
    peer.write_all(b"probe")
        .await
        .expect("caller still connected");
    let (result, _) = tokio::join!(&mut stop, barrier.wait());
    assert!(matches!(result, Err(host_stop::HostStopError::Deadline)));
    assert!(
        peer.write_all(b"probe").await.is_err(),
        "caller leaked its connection"
    );
}

#[test]
fn operator_stop_deadline_does_not_promise_that_an_unresponsive_host_will_exit() {
    assert_eq!(
        host_stop::HostStopError::Deadline.to_string(),
        "The Host did not exit in time. No forced termination was sent. If `codex-router host status` still answers, retry `codex-router host stop`. Otherwise the Host may still be saving session records. Wait and check again."
    );
}

fn refused_stop_frame(message: &str) -> Vec<u8> {
    use codex_router_host::{
        AppServerCondition, ExecutableRelation, HostPhase, HostSnapshot, HostSnapshotDimensions,
        HostTerminalResponse, OperatorFrame, RecoveryBudget, RemoteControlCondition,
        RouterCondition, RouterExecutableRelation, TerminalClassification, encode_operator_frame,
    };
    let snapshot = HostSnapshot::new(HostSnapshotDimensions {
        phase: HostPhase::Steady,
        router: RouterCondition::OwnedReachable,
        app_server: AppServerCondition::Absent,
        remote_control: RemoteControlCondition::Unavailable,
        remote_control_identity: None,
        executable_relation: ExecutableRelation::Unknown,
        router_executable_relation: RouterExecutableRelation::Unknown {
            reason: "caller not admitted".to_owned(),
        },
        recovery_budget: RecoveryBudget::Available,
        last_lifecycle_outcome: None,
    });
    encode_operator_frame(&OperatorFrame::terminal(HostTerminalResponse::new(
        OperatorRequest::StopHost,
        TerminalClassification::Failed,
        snapshot,
        message.to_owned(),
    )))
    .expect("refusal frame")
}

#[tokio::test]
async fn stop_shows_failed_terminal_refusal_at_once_without_waiting_for_deadline() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let _owner = HostInstanceLock::acquire(&paths).expect("retained owner");
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).expect("listener");
    let server = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        peer.read_to_end(&mut request).await.expect("read request");
        peer.write_all(&refused_stop_frame(
            "this local program is not allowed to control the Router",
        ))
        .await
        .expect("write refusal");
        peer.shutdown().await.expect("shutdown");
    });

    let result = host_stop::stop_host(&paths, std::time::Duration::from_secs(10)).await;
    let Err(error) = result else {
        panic!("refused stop must fail");
    };
    assert!(
        matches!(error, host_stop::HostStopError::Refused(ref message) if message.contains("not allowed to control the Router")),
        "expected Refused with message, got: {error:?}"
    );
    server.await.expect("server");
}

#[tokio::test]
async fn stop_shows_refusal_when_peer_rejects_and_closes_before_reading_request() {
    use tokio::io::AsyncWriteExt;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let _owner = HostInstanceLock::acquire(&paths).expect("retained owner");
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).expect("listener");
    let server = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.expect("accept");
        peer.write_all(&refused_stop_frame(
            "this program is not signed by us; use the installed `codex-router`",
        ))
        .await
        .expect("write refusal");
        peer.shutdown().await.expect("shutdown");
        drop(peer);
    });

    let result = host_stop::stop_host(&paths, std::time::Duration::from_secs(10)).await;
    let Err(error) = result else {
        panic!("refused stop must fail");
    };
    assert!(
        matches!(error, host_stop::HostStopError::Refused(ref message) if message.contains("not signed by us")),
        "expected Refused with message, got: {error:?}"
    );
    server.await.expect("server");
}

#[tokio::test]
async fn stop_keeps_waiting_for_host_exit_after_eof_without_a_frame() {
    use tokio::io::AsyncReadExt;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture");
    let paths = HostCoordinationPaths::for_router_root(root.path());
    let _owner = HostInstanceLock::acquire(&paths).expect("retained owner");
    let listener = tokio::net::UnixListener::bind(paths.operator_socket()).expect("listener");
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let stop = EXIT_WAIT.scope(
        barrier.clone(),
        host_stop::stop_host(&paths, STATUS_REQUEST_DEADLINE),
    );
    tokio::pin!(stop);
    tokio::select! {
        _ = barrier.wait() => {}
        _ = &mut stop => panic!("command ended before observing the Host"),
    }
    let (mut peer, _) = listener.accept().await.expect("accept");
    let mut request = Vec::new();
    peer.read_to_end(&mut request).await.expect("read request");
    drop(peer);
    // EOF without a frame must NOT end stop_host early; it must wait until the Host exit wait finishes.
    tokio::task::yield_now().await;
    let (result, _) = tokio::join!(&mut stop, barrier.wait());
    assert!(matches!(result, Err(host_stop::HostStopError::Deadline)));
}
