//! Bounded client-side exchanges with the shared host operator socket.

use std::path::Path;
use std::time::Duration;

use codex_router_host::MAX_OPERATOR_FRAME_BYTES;
use codex_router_host::OperatorFrame;
use codex_router_host::OperatorProtocolError;
use codex_router_host::OperatorRequest;
use codex_router_host::decode_operator_frame;
use codex_router_host::encode_operator_request;
use codex_router_host::{HostProgress, HostTerminalResponse};
use router_clock::RuntimeClock;
use thiserror::Error;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::UnixStream;

/// Bounded operator-client transport or protocol failure.
#[derive(Debug, Error)]
pub enum OperatorClientError {
    /// No foreground owner has published the private operator socket.
    #[error("no shared Codex host is running; run `codex-router host`")]
    HostNotRunning,
    /// Connecting to the owner-only operator socket failed.
    #[error("failed connecting to shared Codex host: {0}")]
    Connect(#[source] std::io::Error),
    /// Writing or half-closing the one request failed.
    #[error("failed writing shared Codex host request: {0}")]
    Write(#[source] std::io::Error),
    /// Reading the bounded response failed.
    #[error("failed reading shared Codex host response: {0}")]
    Read(#[source] std::io::Error),
    /// The complete request/response exchange exceeded its caller-owned bound.
    #[error("shared Codex host request timed out")]
    Timeout,
    /// The host returned an invalid or incomplete response stream.
    #[error(transparent)]
    Protocol(#[from] OperatorProtocolError),
    /// The connection ended without exactly one terminal frame.
    #[error("shared Codex host response omitted its terminal frame")]
    MissingTerminal,
    /// The connection returned data after its terminal frame.
    #[error("shared Codex host response continued after its terminal frame")]
    FramesAfterTerminal,
}

/// Runs one bounded operator request/response exchange over the private socket.
#[cfg(test)]
pub(crate) async fn send_operator_request(
    socket: &Path,
    request: OperatorRequest,
    deadline: Duration,
) -> Result<Vec<OperatorFrame>, OperatorClientError> {
    send_operator_request_with_connect_retry(socket, request, deadline, false, |_| {}).await
}

/// Runs one operator exchange while delivering each decoded frame immediately.
pub(crate) async fn send_operator_request_streaming<F>(
    socket: &Path,
    request: OperatorRequest,
    deadline: Duration,
    on_frame: F,
) -> Result<Vec<OperatorFrame>, OperatorClientError>
where
    F: FnMut(&OperatorFrame),
{
    send_operator_request_with_connect_retry(socket, request, deadline, false, on_frame).await
}

/// Reads a terminal reply using the caller's clock and request budget.
pub(crate) async fn request_operator_terminal(
    socket: &Path,
    request: OperatorRequest,
    clock: &dyn RuntimeClock,
    budget: Duration,
) -> Result<HostTerminalResponse, OperatorClientError> {
    let mut frames = router_clock::timeout(clock, budget, async {
        let stream = connect_operator_socket(socket).await?;
        exchange_operator_frames(stream, request, |_| {}).await
    })
    .await
    .map_err(|_elapsed| OperatorClientError::Timeout)??;
    match frames.pop() {
        Some(OperatorFrame::Terminal(terminal)) => Ok(terminal),
        _ => Err(OperatorClientError::MissingTerminal),
    }
}

pub(super) fn replacement_started_without_terminal(frames: &[OperatorFrame]) -> bool {
    !frames
        .iter()
        .any(|frame| matches!(frame, OperatorFrame::Terminal(_)))
        && frames.iter().any(|frame| {
            matches!(
                frame,
                OperatorFrame::Progress(HostProgress::ReplacementStarting)
            )
        })
}

fn updated_app_server_started_without_terminal(
    request: &OperatorRequest,
    frames: &[OperatorFrame],
) -> bool {
    matches!(request, OperatorRequest::UpdateCodex)
        && !frames
            .iter()
            .any(|frame| matches!(frame, OperatorFrame::Terminal(_)))
        && frames.iter().any(|frame| {
            matches!(
                frame,
                OperatorFrame::Progress(
                    HostProgress::StoppingAppServer | HostProgress::StartingAppServer
                )
            )
        })
}

/// Runs the post-reexec exchange, retrying only while the replacement publishes its socket.
pub(super) async fn send_replacement_operator_request(
    socket: &Path,
    request: OperatorRequest,
    deadline: Duration,
) -> Result<Vec<OperatorFrame>, OperatorClientError> {
    send_operator_request_with_connect_retry(socket, request, deadline, true, |_| {}).await
}

pub(super) async fn send_replacement_operator_request_streaming<F>(
    socket: &Path,
    request: OperatorRequest,
    deadline: Duration,
    on_frame: F,
) -> Result<Vec<OperatorFrame>, OperatorClientError>
where
    F: FnMut(&OperatorFrame),
{
    send_operator_request_with_connect_retry(socket, request, deadline, true, on_frame).await
}

async fn send_operator_request_with_connect_retry(
    socket: &Path,
    request: OperatorRequest,
    deadline: Duration,
    retry_unpublished_socket: bool,
    on_frame: impl FnMut(&OperatorFrame),
) -> Result<Vec<OperatorFrame>, OperatorClientError> {
    let deadline_at = tokio::time::Instant::now() + deadline;
    let stream = loop {
        match tokio::time::timeout_at(deadline_at, connect_operator_socket(socket)).await {
            Ok(Ok(stream)) => break stream,
            Ok(Err(OperatorClientError::HostNotRunning)) => {
                if !retry_unpublished_socket {
                    return Err(OperatorClientError::HostNotRunning);
                }
                if tokio::time::Instant::now() >= deadline_at {
                    return Err(OperatorClientError::Timeout);
                }
                tokio::time::sleep_until(
                    deadline_at.min(tokio::time::Instant::now() + Duration::from_millis(20)),
                )
                .await;
            }
            Ok(Err(error)) => return Err(error),
            Err(_elapsed) => return Err(OperatorClientError::Timeout),
        }
    };
    tokio::time::timeout_at(
        deadline_at,
        exchange_operator_frames(stream, request, on_frame),
    )
    .await
    .map_err(|_elapsed| OperatorClientError::Timeout)?
}

async fn connect_operator_socket(socket: &Path) -> Result<UnixStream, OperatorClientError> {
    UnixStream::connect(socket)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                OperatorClientError::HostNotRunning
            }
            _ => OperatorClientError::Connect(error),
        })
}

pub(super) async fn send_operator_request_bytes(
    stream: &mut UnixStream,
    request: &OperatorRequest,
) -> Result<Option<std::io::Error>, OperatorProtocolError> {
    let request_bytes = encode_operator_request(request)?;
    let write_error = match stream.write_all(&request_bytes).await {
        Ok(()) => stream.shutdown().await.err(),
        Err(error) => Some(error),
    };
    Ok(write_error)
}

pub(super) async fn read_operator_frames(
    stream: &mut UnixStream,
    write_error: Option<std::io::Error>,
    stop_on_terminal: bool,
    mut on_frame: impl FnMut(&OperatorFrame),
) -> Result<(Vec<OperatorFrame>, bool), OperatorClientError> {
    let mut frames = Vec::new();
    let mut terminal_seen = false;
    let mut response_bytes = 0usize;
    let mut reader = BufReader::new(stream);
    loop {
        let mut response_line = Vec::new();
        let read = match reader.read_until(b'\n', &mut response_line).await {
            Ok(read) => read,
            Err(read_error) => {
                if let Some(error) = write_error {
                    return Err(OperatorClientError::Write(error));
                }
                return Err(OperatorClientError::Read(read_error));
            }
        };
        if read == 0 {
            break;
        }
        response_bytes = response_bytes.saturating_add(response_line.len());
        if response_bytes > MAX_OPERATOR_FRAME_BYTES {
            return Err(OperatorClientError::Protocol(
                OperatorProtocolError::FrameTooLarge,
            ));
        }
        if response_line == b"\n" {
            continue;
        }
        if terminal_seen {
            return Err(OperatorClientError::FramesAfterTerminal);
        }
        let frame = match decode_operator_frame(&response_line) {
            Ok(frame) => frame,
            Err(protocol_error) => {
                if let Some(error) = write_error {
                    return Err(OperatorClientError::Write(error));
                }
                return Err(OperatorClientError::Protocol(protocol_error));
            }
        };
        terminal_seen = matches!(frame, OperatorFrame::Terminal(_));
        on_frame(&frame);
        frames.push(frame);
        if terminal_seen && stop_on_terminal {
            break;
        }
    }
    if terminal_seen {
        return Ok((frames, true));
    }
    if let Some(error) = write_error {
        return Err(OperatorClientError::Write(error));
    }
    Ok((frames, false))
}

async fn exchange_operator_frames(
    mut stream: UnixStream,
    request: OperatorRequest,
    on_frame: impl FnMut(&OperatorFrame),
) -> Result<Vec<OperatorFrame>, OperatorClientError> {
    let write_error = send_operator_request_bytes(&mut stream, &request).await?;
    let (frames, terminal_seen) =
        read_operator_frames(&mut stream, write_error, false, on_frame).await?;
    if terminal_seen
        || replacement_started_without_terminal(&frames)
        || updated_app_server_started_without_terminal(&request, &frames)
    {
        return Ok(frames);
    }
    Err(OperatorClientError::MissingTerminal)
}

#[cfg(test)]
#[path = "operator_client_test.rs"]
mod tests;
