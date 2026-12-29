use std::time::Duration;

use codex_router_host::{
    AppServerCondition, ExecutableRelation, HostOperation, HostPhase, HostProgress, HostSnapshot,
    HostSnapshotDimensions, HostTerminalResponse, LifecycleOutcome, LifecycleOutcomeClassification,
    OperatorFrame, OperatorRequest, RecoveryBudget, RemoteControlCondition, RouterCondition,
    TerminalClassification, encode_operator_frame,
};
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use super::{
    OperatorClientError, replacement_started_without_terminal, send_operator_request,
    send_operator_request_streaming,
};
use crate::session_test_host::operator_socket_root;

#[tokio::test(start_paused = true)]
async fn first_connect_reports_missing_host_without_waiting_for_lifecycle_deadline() {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let started_at = tokio::time::Instant::now();

    let result =
        send_operator_request(&socket, OperatorRequest::Status, Duration::from_secs(40)).await;

    assert!(matches!(result, Err(OperatorClientError::HostNotRunning)));
    assert!(started_at.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn streaming_client_delivers_progress_before_terminal_frame()
-> Result<(), Box<dyn std::error::Error>> {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let (progress_seen_tx, progress_seen_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let request = {
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            bytes
        };
        assert!(!request.is_empty());
        stream
            .write_all(
                &encode_operator_frame(&OperatorFrame::Progress(HostProgress::RouterReady))
                    .map_err(std::io::Error::other)?,
            )
            .await?;
        progress_seen_rx.await.map_err(std::io::Error::other)?;
        let snapshot = HostSnapshot::new(HostSnapshotDimensions {
            phase: HostPhase::Steady,
            router: RouterCondition::ExternalReachable,
            app_server: AppServerCondition::Absent,
            remote_control: RemoteControlCondition::Unavailable,
            remote_control_identity: None,
            executable_relation: ExecutableRelation::Unknown,
            router_executable_relation: codex_router_host::RouterExecutableRelation::Unknown {
                reason: "operator response unavailable".to_owned(),
            },
            recovery_budget: RecoveryBudget::Available,
            last_lifecycle_outcome: Some(LifecycleOutcome {
                operation: HostOperation::Status,
                classification: LifecycleOutcomeClassification::Succeeded,
            }),
        });
        stream
            .write_all(
                &encode_operator_frame(&OperatorFrame::terminal(HostTerminalResponse::new(
                    OperatorRequest::Status,
                    TerminalClassification::Succeeded,
                    snapshot,
                    "ok".to_owned(),
                )))
                .map_err(std::io::Error::other)?,
            )
            .await?;
        Ok::<_, std::io::Error>(())
    });
    let mut progress_seen_tx = Some(progress_seen_tx);
    let frames = send_operator_request_streaming(
        &socket,
        OperatorRequest::Status,
        Duration::from_secs(2),
        |frame| {
            if matches!(frame, OperatorFrame::Progress(HostProgress::RouterReady)) {
                let _ = progress_seen_tx
                    .take()
                    .expect("progress callback once")
                    .send(());
            }
        },
    )
    .await?;
    assert!(matches!(
        frames.first(),
        Some(OperatorFrame::Progress(HostProgress::RouterReady))
    ));
    server.await??;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn replacement_progress_accepts_multiple_frames_before_eof()
-> Result<(), Box<dyn std::error::Error>> {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let mut request = Vec::new();
        stream.read_to_end(&mut request).await?;
        for progress in [
            HostProgress::ReplacementStarting,
            HostProgress::StoppingAppServer,
            HostProgress::StoppingRouter,
            HostProgress::ReExecuting,
        ] {
            let bytes = encode_operator_frame(&OperatorFrame::Progress(progress))
                .map_err(std::io::Error::other)?;
            stream.write_all(&bytes).await?;
        }
        Ok::<_, std::io::Error>(())
    });
    let frames = send_operator_request_streaming(
        &socket,
        OperatorRequest::RestartHost {
            executable: std::path::PathBuf::from("/tmp/codex-router"),
        },
        Duration::from_secs(2),
        |_| {},
    )
    .await?;
    assert_eq!(frames.len(), 4);
    assert!(replacement_started_without_terminal(&frames));
    server.await??;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn updated_app_server_progress_survives_missing_terminal_for_recovery_classification()
-> Result<(), Box<dyn std::error::Error>> {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let mut request = Vec::new();
        stream.read_to_end(&mut request).await?;
        for progress in [
            HostProgress::UpdatingAppServer,
            HostProgress::StoppingAppServer,
        ] {
            let bytes = encode_operator_frame(&OperatorFrame::Progress(progress))
                .map_err(std::io::Error::other)?;
            stream.write_all(&bytes).await?;
        }
        Ok::<_, std::io::Error>(())
    });
    let frames = send_operator_request_streaming(
        &socket,
        OperatorRequest::UpdateCodex,
        Duration::from_secs(2),
        |_| {},
    )
    .await?;
    assert_eq!(frames.len(), 2);
    server.await??;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn immediate_refusal_before_request_read_returns_terminal_reason_even_if_write_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let (closed_tx, closed_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let snapshot = HostSnapshot::new(HostSnapshotDimensions {
            phase: HostPhase::Steady,
            router: RouterCondition::Unavailable,
            app_server: AppServerCondition::Absent,
            remote_control: RemoteControlCondition::Unavailable,
            remote_control_identity: None,
            executable_relation: ExecutableRelation::Unknown,
            router_executable_relation: codex_router_host::RouterExecutableRelation::Unknown {
                reason: "caller not admitted".to_owned(),
            },
            recovery_budget: RecoveryBudget::Available,
            last_lifecycle_outcome: None,
        });
        let refusal = encode_operator_frame(&OperatorFrame::terminal(HostTerminalResponse::new(
            OperatorRequest::Status,
            TerminalClassification::Failed,
            snapshot,
            "this program is not signed by us; use the installed `codex-router`".to_owned(),
        )))
        .map_err(std::io::Error::other)?;
        // Write refusal and close immediately without reading client's request.
        stream.write_all(&refusal).await?;
        stream.shutdown().await?;
        drop(stream);
        let _ = closed_tx.send(());
        Ok::<_, std::io::Error>(())
    });

    let stream = tokio::net::UnixStream::connect(&socket).await?;
    // Wait until the server has closed its end so client's write/shutdown hits BrokenPipe.
    closed_rx.await?;
    let frames = super::exchange_operator_frames(stream, OperatorRequest::Status, |_| {}).await?;
    assert!(matches!(
        frames.as_slice(),
        [OperatorFrame::Terminal(terminal)]
            if terminal.classification() == TerminalClassification::Failed
                && terminal.message().contains("not signed by us")
    ));
    server.await??;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn immediate_close_without_terminal_frame_returns_write_error()
-> Result<(), Box<dyn std::error::Error>> {
    let root = operator_socket_root();
    let socket = root.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let (closed_tx, closed_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        drop(stream);
        let _ = closed_tx.send(());
        Ok::<_, std::io::Error>(())
    });

    let stream = tokio::net::UnixStream::connect(&socket).await?;
    closed_rx.await?;
    let result = super::exchange_operator_frames(stream, OperatorRequest::Status, |_| {}).await;
    assert!(matches!(result, Err(OperatorClientError::Write(_))));
    server.await??;
    Ok(())
}
