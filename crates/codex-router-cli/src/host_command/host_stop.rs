//! Stop requests reuse the Host's signal path; only process exit and lock release prove success.

use std::fs::{OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codex_router_host::{
    HostCoordinationPaths, OperatorFrame, OperatorRequest, TerminalClassification,
};
use thiserror::Error;
use tokio::net::UnixStream;

use super::operator_client::{
    OperatorClientError, read_operator_frames, send_operator_request_bytes,
};
use super::process_exit_observer::ProcessExitObserver;

pub(super) enum HostStopOutcome {
    Stopped,
    NotRunning,
}

impl HostStopOutcome {
    pub(super) const fn message(&self) -> &'static str {
        match self {
            Self::Stopped => "Host stopped.",
            Self::NotRunning => "Host is not running.",
        }
    }
}

#[derive(Debug, Error)]
pub enum HostStopError {
    #[error(
        "The Host did not exit in time. No forced termination was sent. If `codex-router host status` still answers, retry `codex-router host stop`. Otherwise the Host may still be saving session records. Wait and check again."
    )]
    Deadline,
    #[error(
        "The stop request timed out before delivery was confirmed. No forced termination was sent."
    )]
    RequestDeadline,
    #[error("Host lock is still held; shutdown could not be confirmed")]
    LockHeld,
    #[error("Host operator peer has no verifiable same-owner process identity")]
    PeerIdentity,
    #[error("Host operator socket path is too long for a Unix socket: {}", .path.display())]
    SocketPathTooLong { path: PathBuf },
    #[error("{0}")]
    Refused(String),
    #[error("Host stop failed: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Protocol(#[from] codex_router_host::OperatorProtocolError),
}

pub(super) async fn stop_host(
    paths: &HostCoordinationPaths,
    deadline: Duration,
) -> Result<HostStopOutcome, HostStopError> {
    let deadline_at = std::time::Instant::now() + deadline;
    let pending_stop = tokio::time::timeout(deadline, async {
        match require_released_lock(paths.instance_lock()) {
            Ok(()) => return Ok(None),
            Err(HostStopError::LockHeld) => {}
            Err(error) => return Err(error),
        }
        std::os::unix::net::SocketAddr::from_pathname(paths.operator_socket()).map_err(|_| {
            HostStopError::SocketPathTooLong {
                path: paths.operator_socket().to_owned(),
            }
        })?;
        let mut stream = match UnixStream::connect(paths.operator_socket()).await {
            Ok(stream) => stream,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                require_released_lock(paths.instance_lock())?;
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let peer = stream.peer_cred()?;
        if peer.uid() != nix::unistd::getuid().as_raw() {
            return Err(HostStopError::PeerIdentity);
        }
        let process_id = peer
            .pid()
            .filter(|pid| *pid > 0)
            .ok_or(HostStopError::PeerIdentity)?;
        // Register before sending: a fast orderly shutdown must not outrun observation.
        let exit = ProcessExitObserver::observe(process_id)?;
        let write_error =
            send_operator_request_bytes(&mut stream, &OperatorRequest::StopHost).await?;
        Ok(Some((exit, stream, write_error)))
    })
    .await
    .map_err(|_| HostStopError::RequestDeadline)??;
    // macOS needs the peer to remain connected for a late accept to verify
    // the caller. EOF above ends the request, but keep the read half alive.
    let Some((exit, mut connection, write_error)) = pending_stop else {
        return Ok(HostStopOutcome::NotRunning);
    };
    let exit_result = {
        let exit_wait = exit.wait(deadline_at);
        tokio::pin!(exit_wait);
        let response_read = read_operator_frames(&mut connection, write_error, true, |_| {});
        tokio::pin!(response_read);
        let mut reading_response = true;
        loop {
            tokio::select! {
                result = &mut exit_wait => break result,
                read_result = &mut response_read, if reading_response => {
                    reading_response = false;
                    match read_result {
                        Ok((frames, _)) => {
                            if let Some(message) = failed_terminal_message(&frames) {
                                return Err(HostStopError::Refused(message.to_owned()));
                            }
                        }
                        Err(OperatorClientError::Write(error)) => {
                            return Err(HostStopError::Io(error));
                        }
                        Err(
                            OperatorClientError::Read(_)
                            | OperatorClientError::Protocol(_)
                            | OperatorClientError::FramesAfterTerminal
                            | OperatorClientError::MissingTerminal
                            | OperatorClientError::Timeout
                            | OperatorClientError::Connect(_)
                            | OperatorClientError::HostNotRunning,
                        ) => {}
                    }
                }
            }
        }
    };
    exit_result.map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut {
            HostStopError::Deadline
        } else {
            HostStopError::Io(error)
        }
    })?;
    require_released_lock(paths.instance_lock())?;
    Ok(HostStopOutcome::Stopped)
}

fn failed_terminal_message(frames: &[OperatorFrame]) -> Option<&str> {
    frames.iter().find_map(|frame| match frame {
        OperatorFrame::Terminal(response)
            if response.classification() == TerminalClassification::Failed =>
        {
            Some(response.message())
        }
        OperatorFrame::Progress(_) | OperatorFrame::Terminal(_) => None,
    })
}

fn require_released_lock(path: &Path) -> Result<(), HostStopError> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(HostStopError::LockHeld),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}
